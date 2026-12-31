use crate::RenderLayer;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{RenderMetadata, Transform};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RenderAssetKind {
    Material,
    Texture,
    Sprite,
    SpriteAtlas,
    StaticMesh,
    AnimatedMesh,
    PartsRig,
    Audio,
    Font,
    Shader,
}

impl RenderAssetKind {
    pub const fn accepted_prefixes(self) -> &'static [&'static str] {
        match self {
            Self::Material => &["material/", "voxel-material/"],
            Self::Texture => &["texture/"],
            Self::Sprite => &["sprite/", "sprite-sheet/"],
            Self::SpriteAtlas => &["sprite-sheet/", "sprite/"],
            Self::StaticMesh => &["mesh/"],
            Self::AnimatedMesh => &["mesh-animation/", "animated-mesh/"],
            Self::PartsRig => &["parts-rig/"],
            Self::Audio => &["audio/"],
            Self::Font => &["font/"],
            Self::Shader => &["shader/"],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderAssetError {
    InvalidSkyBlendAmount,
    EmptyId,
    WrongKind {
        id: String,
        expected: RenderAssetKind,
    },
}

pub fn validate_asset_id(id: &str, expected: RenderAssetKind) -> Result<(), RenderAssetError> {
    if id.is_empty() {
        return Err(RenderAssetError::EmptyId);
    }
    if !expected
        .accepted_prefixes()
        .iter()
        .any(|prefix| id.starts_with(prefix) && id.len() > prefix.len())
    {
        return Err(RenderAssetError::WrongKind {
            id: id.to_string(),
            expected,
        });
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MaterialUvStrategy {
    #[default]
    Flat,
    Planar,
    Atlas,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum MaterialAlphaModeDescriptor {
    #[default]
    Opaque,
    Mask {
        cutoff: f32,
    },
    Blend,
}

impl MaterialAlphaModeDescriptor {
    fn is_opaque(&self) -> bool {
        matches!(self, Self::Opaque)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum VoxelSurfaceAlphaModeDescriptor {
    Opaque,
    Mask { cutoff: f32 },
    Blend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoxelAtlasPaddingDescriptor {
    pub left: u16,
    pub right: u16,
    pub bottom: u16,
    pub top: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoxelAtlasRegionDescriptor {
    pub id: String,
    pub content_min: [u32; 2],
    pub content_extent: [u32; 2],
    pub padding: VoxelAtlasPaddingDescriptor,
    pub inset: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum VoxelSurfaceMappingDescriptor {
    Repeat {
        texture: String,
        texture_version: u32,
        texture_identity: String,
        tile_scale_cells: [f32; 2],
        tile_origin_cells: [f32; 2],
    },
    Atlas {
        atlas: String,
        atlas_version: u32,
        atlas_identity: String,
        texture: String,
        texture_version: u32,
        texture_identity: String,
        region: VoxelAtlasRegionDescriptor,
        tile_scale_cells: [f32; 2],
        tile_origin_cells: [f32; 2],
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoxelSurfaceDescriptor {
    pub schema_version: u32,
    pub filter: TextureFilter,
    pub wrap: TextureWrap,
    pub alpha_mode: VoxelSurfaceAlphaModeDescriptor,
    pub mapping: VoxelSurfaceMappingDescriptor,
}

impl VoxelSurfaceDescriptor {
    /// Checks a voxel surface's values. Its identities, schema and
    /// provenance are the Engine's or the catalog's, taken as written.
    /// Refused: a non-finite cutoff, tile scale or tile origin, which the
    /// shader divides and offsets texture space by. Perceived, drawn as
    /// given: a wrap the mapping does not use, an atlas region the shader
    /// samples as written, a cutoff outside 0 to 1, a tile scale outside
    /// 1/256 to 4096 cells and an origin past 2^24 cells.
    pub fn validate(
        &self,
    ) -> Result<Option<VoxelSurfaceDescriptorError>, VoxelSurfaceDescriptorError> {
        let mut perceived = None;
        // A cutoff is only compared with alpha, but a non-finite one reaches
        // the frame diffs, which a scene snapshot writes as null and cannot
        // read back.
        if let VoxelSurfaceAlphaModeDescriptor::Mask { cutoff } = self.alpha_mode {
            if !cutoff.is_finite() {
                return Err(VoxelSurfaceDescriptorError::InvalidAlphaCutoff);
            }
            if !(0.0..=1.0).contains(&cutoff) {
                perceived.get_or_insert(VoxelSurfaceDescriptorError::InvalidAlphaCutoff);
            }
        }
        let (scale, origin) = match &self.mapping {
            VoxelSurfaceMappingDescriptor::Repeat {
                tile_scale_cells,
                tile_origin_cells,
                ..
            } => {
                if self.wrap != TextureWrap::Repeat {
                    perceived.get_or_insert(VoxelSurfaceDescriptorError::InvalidWrap);
                }
                (tile_scale_cells, tile_origin_cells)
            }
            VoxelSurfaceMappingDescriptor::Atlas {
                region,
                tile_scale_cells,
                tile_origin_cells,
                ..
            } => {
                if self.wrap != TextureWrap::Clamp {
                    perceived.get_or_insert(VoxelSurfaceDescriptorError::InvalidWrap);
                }
                if region.content_extent.contains(&0) {
                    perceived.get_or_insert(VoxelSurfaceDescriptorError::InvalidAtlasRegion);
                }
                (tile_scale_cells, tile_origin_cells)
            }
        };
        // The shaders divide texture space by the scale.
        if !scale
            .iter()
            .all(|value| value.is_finite() && value.abs() >= f32::MIN_POSITIVE)
        {
            return Err(VoxelSurfaceDescriptorError::InvalidTileScale);
        }
        if !origin.iter().all(|value| value.is_finite()) {
            return Err(VoxelSurfaceDescriptorError::InvalidTileOrigin);
        }
        if scale
            .iter()
            .any(|value| !(1.0 / 256.0..=4_096.0).contains(value))
        {
            perceived.get_or_insert(VoxelSurfaceDescriptorError::InvalidTileScale);
        }
        if origin.iter().any(|value| value.abs() > 16_777_216.0) {
            perceived.get_or_insert(VoxelSurfaceDescriptorError::InvalidTileOrigin);
        }
        Ok(perceived)
    }

    pub fn texture(&self) -> &str {
        self.texture_id()
    }

    fn texture_id(&self) -> &String {
        match &self.mapping {
            VoxelSurfaceMappingDescriptor::Repeat { texture, .. }
            | VoxelSurfaceMappingDescriptor::Atlas { texture, .. } => texture,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoxelSurfaceDescriptorError {
    InvalidAlphaCutoff,
    InvalidAtlasRegion,
    InvalidWrap,
    InvalidTileScale,
    InvalidTileOrigin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenderMaterialDescriptor {
    pub id: String,
    /// The product's material this is a copy of the Engine draws with
    /// (`copied_as`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_of: Option<String>,
    pub color: [f32; 4],
    pub texture: Option<String>,
    pub roughness: f32,
    /// 0 for dielectrics; 1 for metals, whose specular takes the base colour
    /// and which lose their diffuse.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub metalness: f32,
    pub texture_tint: [f32; 4],
    pub emission_color: [f32; 3],
    pub emission_intensity: f32,
    pub uv_strategy: MaterialUvStrategy,
    #[serde(
        default,
        skip_serializing_if = "MaterialAlphaModeDescriptor::is_opaque"
    )]
    pub alpha_mode: MaterialAlphaModeDescriptor,
    #[serde(default, skip_serializing_if = "is_false")]
    pub double_sided: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voxel_surface: Option<VoxelSurfaceDescriptor>,
    /// A tangent-space normal map (x right, y up the image; glTF), read
    /// through the same uv (and voxel tiling) as the base texture. Its
    /// texture holds data, so it is retained with a linear colour space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_map: Option<MaterialNormalMapDescriptor>,
    /// Draw the base colour as it is: no lights, shadows or emission, and no
    /// map beyond the base texture (the standard shader's `UNLIT`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub unlit: bool,
    /// Shade each triangle flat from its own plane, whatever normals the
    /// mesh carries, with no normal map (the standard shader's
    /// `FLAT_SHADING`): low-poly props read as faceted.
    #[serde(default, skip_serializing_if = "is_false")]
    pub flat_shading: bool,
    /// Stay dry under the scene's wetness (`WetnessDescriptor`): the
    /// surface is shaded as on a dry day beside wet ones, such as a
    /// sheltered sign, an awning's underside or a waxed hull.
    #[serde(default, skip_serializing_if = "is_false")]
    pub keep_dry: bool,
    /// Scatter copies drawn with it sink toward their origin under the
    /// scene's snow and pale toward its colour (`SnowDescriptor`), as much
    /// as the snow lies and only under the open sky: grass and flowers
    /// under a cover.
    #[serde(default, skip_serializing_if = "is_false")]
    pub sinks_under_snow: bool,
    /// A billboard mesh's sprite shading (`MeshPayloadDescriptor::billboard`):
    /// how a scattered copy drawn with this material lights and sways as a
    /// sprite does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billboard: Option<MaterialBillboardDescriptor>,
    /// Sway in the scene's wind (`WindDescriptor`; the standard shader's
    /// `WIND`): the part leans with height above its origin and its vertices
    /// flutter by their colour's alpha, in the shadow maps too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wind: Option<MaterialWindDescriptor>,
    /// A leaf or needle surface (the standard shader's `FOLIAGE`): light on
    /// its far side comes through, a masked one keeps the share of a pixel
    /// its texels cover as it shrinks with distance, and lighter meshes and
    /// cards made of the mesh thin these parts and not its branches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foliage: Option<MaterialFoliageDescriptor>,
    /// A water surface (the standard shader's `WATER`): a blended material
    /// tinted by the depth of the scene behind it, with foam along the
    /// shore, rippling normals and a Fresnel alpha.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water: Option<MaterialWaterDescriptor>,
    /// A blended material casts no shadow unless it asks to: then its parts
    /// cast as opaque ones do.
    #[serde(default, skip_serializing_if = "is_false")]
    pub translucent_shadow: bool,
    /// Coloured sunlight let through a blended material's shadow (linear RGB,
    /// each 0 to 1): `[0, 0, 0]` (the default) lets `translucent_shadow`
    /// decide whether the material casts a dark shadow or none. A non-zero
    /// value casts a tinted sun shadow; on a textured material the base
    /// texture's RGB and alpha modulate the transmitted tint.
    #[serde(default, skip_serializing_if = "is_zero_rgb")]
    pub shadow_transmission: [f32; 3],
    /// Thin glass refraction on a blended material (0 to 1; 0, the default,
    /// does not refract; the standard shader's `GLASS_REFRACTION`). Shifts
    /// the opaque scene behind the pane through its normal map and face
    /// angle. Unused on opaque, masked or water materials.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub refraction: f32,
    /// Reflect what the view shows (the standard shader's
    /// `SCREEN_REFLECTION`): the roughness up to which a surface mirrors the
    /// opaque scene, by the view's screen-space march
    /// (`RendererSettingsDescriptor::screen_reflections`) and its rays
    /// (`ray_traced_reflections`), fully below half of it and fading out
    /// toward it. 0 (the default) reflects only the sky and probes. A
    /// blended material's alpha does not thin its reflection, as in glass;
    /// water reflects through its own stage.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub screen_reflection: f32,
    /// Multiplies the emission colour and intensity, read through the same
    /// uv as the base texture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emission_map: Option<MaterialEmissionMapDescriptor>,
    /// Scales the ambient, hemisphere and sky light the surface takes, read
    /// through the same uv as the base texture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occlusion_map: Option<MaterialOcclusionMapDescriptor>,
    /// Sample the base texture (and normal map) from three axis planes
    /// blended by the surface normal, instead of the mesh uv. The planes use
    /// voxel cube faces' texture bases, over the mesh's texture positions
    /// (absolute cells on voxel chunks) or else its object-space positions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triplanar: Option<MaterialTriplanarDescriptor>,
    /// Scales then offsets the uv the base texture and normal map read: on
    /// triplanar planes, repeats per mesh unit. A voxel surface tiles by its
    /// own mapping instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture_transform: Option<MaterialTextureTransformDescriptor>,
    /// Sample the base texture and normal map as randomly offset and rotated
    /// hexagonal tiles blended together, so a repeating texture shows no
    /// grid. Not on a voxel surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stochastic_tiling: Option<MaterialStochasticTilingDescriptor>,
    /// A product shader that shades this material in place of the standard
    /// shade stage, with its parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shader: Option<MaterialShaderDescriptor>,
    /// More voxel surface textures blended over this one by a voxel mesh's
    /// terrain layer weights: this material's own texture, normal map and
    /// tiling are layer 0. Only a voxel surface material has layers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terrain_layers: Option<MaterialTerrainLayersDescriptor>,
}

/// How a billboard copy lights, as `SpriteLightingMode` does: unlit or by the
/// material's own surface, or by a dome over its frame, a normal map, or a
/// height in the normal map's slot or the colour texture's red.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MaterialBillboardLighting {
    #[default]
    Flat,
    Dome,
    NormalMap,
    Height,
    ColorHeight,
}

/// A billboard copy's sprite shading: its lighting, with a sprite's normal
/// strength and bias; `size`, the quad's width and height in metres; `frame`,
/// the atlas frame's uv as min x, min y, max x, max y; whether its wind
/// bend leans in whole texels, row by row; whether it turns against the
/// camera's heading (`BillboardMode::CylindricalView`) rather than toward its
/// position; and the share of the copy's own yaw it keeps
/// (`SpriteMaterialDescriptor::authored_facing`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialBillboardDescriptor {
    pub lighting: MaterialBillboardLighting,
    pub normal_strength: f32,
    pub normal_bias: f32,
    pub size: [f32; 2],
    pub frame: [f32; 4],
    pub whole_texels: bool,
    #[serde(default)]
    pub heading: bool,
    #[serde(default)]
    pub authored_facing: f32,
}

/// How many layers a terrain layer material has at most, its own first.
pub const MAX_TERRAIN_LAYERS: usize = 32;

/// How many layers a material blends over its own.
pub const MAX_MATERIAL_TERRAIN_LAYERS: usize = MAX_TERRAIN_LAYERS - 1;

/// How many layers a product mesh's four weights stand for.
pub const MAX_PRODUCT_LAYER_PALETTE: usize = 4;

/// A product mesh's layer palette (`MeshPayloadDescriptor::layer_palette`),
/// or None when it names more layers than its four weights hold or a layer
/// no material has.
pub fn layer_palette(layers: &[u32]) -> Option<Vec<u8>> {
    (layers.len() <= MAX_PRODUCT_LAYER_PALETTE
        && layers
            .iter()
            .all(|&layer| (layer as usize) < MAX_TERRAIN_LAYERS))
    .then(|| layers.iter().map(|&layer| layer as u8).collect())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialTerrainLayersDescriptor {
    /// Layers 1 to 31, in layer order. A mesh's weights name the layers
    /// they stand for (`MeshPayloadDescriptor::layer_palette`), and each
    /// pixel draws the four it weighs most. The layers' maps draw at the
    /// size of the largest.
    pub layers: Vec<MaterialTerrainLayerDescriptor>,
    /// The weights are raised to this power (1 or more) before they are
    /// normalized: 1 blends them as they are, higher narrows each transition
    /// toward the dominant layer.
    pub contrast: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialTerrainLayerDescriptor {
    /// The layer's texture and its tiling.
    pub voxel_surface: VoxelSurfaceDescriptor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_map: Option<MaterialNormalMapDescriptor>,
    /// The layer's own colour, linear RGB over its texture; None draws it in
    /// the base material's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[f32; 3]>,
    /// The layer's own roughness; None gives it the base material's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
}

/// How a material moves in the wind: `bend` is how far each metre of a
/// vertex's height above the part's origin leans with the wind at unit
/// strength, in metres (a trunk, a stalk); `bow` is the height in metres, of
/// the mesh's own, below which it holds stiff, the lean growing with
/// `height² / (height + bow)` as a trunk bends (0, the default: it leans
/// straight, as a stalk); `flutter` is how far a vertex
/// circles at unit strength, in metres, times its colour's alpha (leaves,
/// grass tips; the whole mesh without vertex colours). All finite and
/// non-negative.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialWindDescriptor {
    pub bend: f32,
    pub flutter: f32,
    #[serde(default)]
    pub bow: f32,
}

impl MaterialWindDescriptor {
    /// The straight lean, a metre, that stands a part `top` metres high where
    /// the bend and the bow have its top: what a shear alone can follow.
    pub fn straight(&self, top: f32) -> f32 {
        if self.bow > 0.0 {
            let top = top.max(0.0);
            self.bend * top / (top + self.bow)
        } else {
            self.bend
        }
    }
}

impl MaterialWindDescriptor {
    pub fn valid(&self) -> bool {
        let non_negative = |value: f32| value.is_finite() && value >= 0.0;
        non_negative(self.bend) && non_negative(self.flutter) && non_negative(self.bow)
    }
}

/// A leaf's `transmission`: the share of the light falling on its far side
/// that comes through, a channel each, times its base colour.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialFoliageDescriptor {
    pub transmission: [f32; 3],
}

/// How a water material draws: the view through it turns from
/// `shallow_color` to `deep_color` (linear RGB, multiplied by the material's
/// colour and texture) by `e` every `depth_scale` metres of water along the
/// view ray, and turns opaque with it; foam (white) covers the surface
/// where the scene lies within `shoreline_width` metres below it and the
/// foam texture (the material shader's `TextureA`, scrolled by
/// `foam_scroll` repeats per second; rolling bands without one) exceeds
/// `foam_threshold` (0 to 1); steep sides and undersides do not foam. The
/// material's normal map, scrolled by
/// `normal_scroll_a`, and `ripple_texture` as a second normal map scrolled
/// by `normal_scroll_b`, ripple the surface (procedural ripples without
/// either), read over the ground every `wave_scale` metres (along the face of
/// a steep side, the second axis up) and scaled by
/// `ripple_scale`. The foam and ripple textures take a product shader's two
/// texture slots (`product_map_a`, `product_map_b`).
///
/// With `absorption_distance` or `refraction` above 0 the water reads a copy
/// of the opaque scene's colour (render-wgpu `water.rs`): what it shows
/// through itself keeps `absorption_color` of its light every
/// `absorption_distance` metres of water along the view ray, and shifts
/// along the ripples' tilt by `refraction` metres per metre of water.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialWaterDescriptor {
    pub shallow_color: [f32; 3],
    pub deep_color: [f32; 3],
    pub depth_scale: f32,
    pub shoreline_width: f32,
    pub foam_threshold: f32,
    pub foam_scroll: [f32; 2],
    pub normal_scroll_a: [f32; 2],
    pub normal_scroll_b: [f32; 2],
    pub wave_scale: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foam_texture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ripple_texture: Option<String>,
    /// Scales the ripples' slopes, the maps' or the procedural ones: 0 draws
    /// a flat surface. The material request's normal scale.
    #[serde(default = "one")]
    pub ripple_scale: f32,
    /// Linear RGB, 0 to 1: the share of each channel of the scene behind
    /// that survives `absorption_distance` metres of water.
    #[serde(default = "white")]
    pub absorption_color: [f32; 3],
    /// Metres; 0 absorbs nothing.
    #[serde(default)]
    pub absorption_distance: f32,
    /// 0 to 1; 0 does not refract.
    #[serde(default)]
    pub refraction: f32,
}

impl MaterialWaterDescriptor {
    /// The most `refraction` takes.
    pub const MAX_REFRACTION: f32 = 1.0;

    /// Finite values: non-negative colours, a positive depth and wave scale,
    /// a non-negative shoreline width, a threshold within 0 to 1, an
    /// absorption colour within 0 to 1, a non-negative absorption distance
    /// and a refraction within 0 to `MAX_REFRACTION`.
    pub fn valid(&self) -> bool {
        let non_negative = |value: f32| value.is_finite() && value >= 0.0;
        let positive = |value: f32| value.is_finite() && value > 0.0;
        self.shallow_color.iter().all(|&value| non_negative(value))
            && self.deep_color.iter().all(|&value| non_negative(value))
            && positive(self.depth_scale)
            && non_negative(self.shoreline_width)
            && (0.0..=1.0).contains(&self.foam_threshold)
            && positive(self.wave_scale)
            && [self.foam_scroll, self.normal_scroll_a, self.normal_scroll_b]
                .iter()
                .all(|scroll| scroll.iter().all(|value| value.is_finite()))
            && self.ripple_scale.is_finite()
            && self
                .absorption_color
                .iter()
                .all(|value| (0.0..=1.0).contains(value))
            && non_negative(self.absorption_distance)
            && (0.0..=Self::MAX_REFRACTION).contains(&self.refraction)
    }

    /// Every value finite; the shader floors its scales and widths
    /// (`world.wgsl`), so only a NaN or an infinity breaks it.
    pub fn finite(&self) -> bool {
        self.shallow_color
            .iter()
            .chain(&self.deep_color)
            .chain(&self.foam_scroll)
            .chain(&self.normal_scroll_a)
            .chain(&self.normal_scroll_b)
            .chain(&self.absorption_color)
            .chain([
                &self.depth_scale,
                &self.shoreline_width,
                &self.foam_threshold,
                &self.wave_scale,
                &self.ripple_scale,
                &self.absorption_distance,
                &self.refraction,
            ])
            .all(|value| value.is_finite())
    }

    /// Whether the water reads the opaque scene's colour behind it: it
    /// absorbs or refracts.
    pub fn reads_scene(&self) -> bool {
        self.absorption_distance > 0.0 || self.refraction > 0.0
    }
}

fn white() -> [f32; 3] {
    [1.0; 3]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialShaderDescriptor {
    /// A defined `ShaderDescriptor`.
    pub shader: String,
    /// The shader's own values, `material.parameters` in WGSL.
    pub parameters: [[f32; 4]; MATERIAL_SHADER_PARAMETERS],
    /// The shader's own textures by slot, `product_map_a` and
    /// `product_map_b` in WGSL (white when absent).
    #[serde(default, skip_serializing_if = "no_shader_textures")]
    pub textures: [Option<String>; MATERIAL_SHADER_TEXTURES],
    /// How far, in metres, the shader's `displace` stage may move a vertex
    /// from where the part's transform puts it: the parts drawn with this
    /// material cull by their bounds grown this far. Finite and
    /// non-negative; 0 culls by the mesh's bounds alone.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub displacement_bound: f32,
    /// Skinned meshes draw it: the renderer makes the variants a skinned
    /// mesh draws it with as the material is made, so a skinned part's first
    /// draw does not wait for them.
    #[serde(default, skip_serializing_if = "is_false")]
    pub skinned: bool,
}

/// How many textures of its own a product shader can sample.
pub const MATERIAL_SHADER_TEXTURES: usize = 2;

/// How many vectors of its own values a product shader's material holds.
pub const MATERIAL_SHADER_PARAMETERS: usize = 8;

fn no_shader_textures(textures: &[Option<String>; MATERIAL_SHADER_TEXTURES]) -> bool {
    textures.iter().all(Option::is_none)
}

/// A product shader: one WGSL module imported as `rusty::product`, defining
/// `fn shade(surface: Surface) -> vec4<f32>` (render-shaders). `path` is the
/// content path its errors name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShaderDescriptor {
    pub id: String,
    pub path: String,
    pub source: String,
    /// The shader's own keywords this variant is compiled with, as shader
    /// defs (`#ifdef DISSOLVE`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
}

impl ShaderDescriptor {
    pub fn validate(&self) -> Result<(), RenderAssetError> {
        validate_asset_id(&self.id, RenderAssetKind::Shader)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialTriplanarDescriptor {
    /// Blend weights are |normal| to this power: higher keeps each plane
    /// sharper, nearer box projection; 1 blends widely.
    pub sharpness: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialTextureTransformDescriptor {
    /// Repeats per uv unit (per mesh unit on triplanar planes).
    pub scale: [f32; 2],
    /// Added after scaling, in repeats.
    pub offset: [f32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialStochasticTilingDescriptor {
    /// Tile blend weights are raised to this power (1 or more): 1 blends
    /// tiles widely, softening the texture; higher keeps each tile crisp,
    /// with narrower transitions.
    pub contrast: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialNormalMapDescriptor {
    pub texture: String,
    /// Scales the map's x and y (0 flattens it).
    pub scale: f32,
}

/// A material's emission map (a GLB's emissive texture): its colour
/// multiplies the emission colour and intensity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialEmissionMapDescriptor {
    pub texture: String,
}

/// A material's occlusion map (a GLB's occlusion texture at full strength):
/// its red channel scales the ambient, hemisphere and sky light the surface
/// takes. It holds data, so it is retained with a linear colour space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialOcclusionMapDescriptor {
    pub texture: String,
    /// How far the map's occlusion darkens the ambient, hemisphere and sky
    /// light: 1 (the default) applies it fully, 0 not at all.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub strength: f32,
    /// The map is packed occlusion, roughness and metalness (glTF's R, G,
    /// B, linear): its green multiplies the material's roughness and its
    /// blue the metalness. False reads the red channel alone.
    #[serde(default, skip_serializing_if = "is_false")]
    pub roughness_metalness: bool,
}

impl MaterialOcclusionMapDescriptor {
    /// A map whose red channel is occlusion, applied fully.
    pub fn occlusion(texture: impl Into<String>) -> Self {
        Self {
            texture: texture.into(),
            strength: 1.0,
            roughness_metalness: false,
        }
    }

    /// A packed occlusion, roughness, metalness map.
    pub fn occlusion_roughness_metalness(texture: impl Into<String>, strength: f32) -> Self {
        Self {
            texture: texture.into(),
            strength,
            roughness_metalness: true,
        }
    }
}

fn one() -> f32 {
    1.0
}

fn is_one(value: &f32) -> bool {
    *value == 1.0
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

fn is_zero_rgb(value: &[f32; 3]) -> bool {
    *value == [0.0; 3]
}

impl RenderMaterialDescriptor {
    /// A copy under an id of the Engine's own, as a voxel scene draws with.
    /// What a product says of its material goes for the copy too.
    pub fn copied_as(mut self, id: String) -> Self {
        self.copy_of = Some(self.copy_of.unwrap_or(self.id));
        self.id = id;
        self
    }

    /// The id by which a product's words name the material.
    pub fn product_id(&self) -> &str {
        self.copy_of.as_deref().unwrap_or(&self.id)
    }

    /// Whether the material gives light of its own.
    pub fn glows(&self) -> bool {
        self.emission_intensity > 0.0 && self.emission_color.iter().any(|part| *part > 0.0)
    }

    /// Whether a voxel volume ([`crate::VoxelVolume`]) shows the material as a
    /// mesh does. Its cells stay where they are and are no water, so one that
    /// sways or is water loses that. `shades` says of a product's shader, by
    /// its id, whether cells look with it as a mesh does. It has no say in
    /// where a volume's cells have holes, which on a mesh it has by the alpha
    /// it returns.
    pub fn volumes_show(&self, shades: impl Fn(&str) -> bool) -> bool {
        let holes = matches!(self.alpha_mode, MaterialAlphaModeDescriptor::Mask { .. })
            || (self.voxel_surface.as_ref()).is_some_and(|surface| {
                matches!(
                    surface.alpha_mode,
                    VoxelSurfaceAlphaModeDescriptor::Mask { .. }
                )
            });
        self.water.is_none()
            && self.wind.is_none()
            && (self.shader.as_ref()).is_none_or(|used| !holes && shades(&used.shader))
    }

    /// A white, fully rough, opaque material with nothing else to it: what
    /// a definition names its own fields over.
    pub fn plain(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            copy_of: None,
            color: [1.0; 4],
            texture: None,
            roughness: 1.0,
            metalness: 0.0,
            texture_tint: [1.0; 4],
            emission_color: [0.0; 3],
            emission_intensity: 0.0,
            uv_strategy: MaterialUvStrategy::Flat,
            alpha_mode: MaterialAlphaModeDescriptor::Opaque,
            double_sided: false,
            voxel_surface: None,
            normal_map: None,
            unlit: false,
            flat_shading: false,
            keep_dry: false,
            sinks_under_snow: false,
            billboard: None,
            wind: None,
            foliage: None,
            water: None,
            translucent_shadow: false,
            shadow_transmission: [0.0; 3],
            refraction: 0.0,
            screen_reflection: 0.0,
            emission_map: None,
            occlusion_map: None,
            triplanar: None,
            texture_transform: None,
            stochastic_tiling: None,
            shader: None,
            terrain_layers: None,
        }
    }

    /// Every texture the material reads.
    pub fn textures(&self) -> impl Iterator<Item = &String> {
        let shader = self.shader.iter();
        (self.own_textures()).chain(shader.flat_map(|shader| shader.textures.iter().flatten()))
    }

    /// Those the standard shader reads: its base texture, then its maps', its
    /// water's and its terrain layers'.
    pub fn own_textures(&self) -> impl Iterator<Item = &String> {
        self.texture
            .iter()
            .chain(self.normal_map.iter().map(|map| &map.texture))
            .chain(self.emission_map.iter().map(|map| &map.texture))
            .chain(self.occlusion_map.iter().map(|map| &map.texture))
            .chain(
                self.water
                    .iter()
                    .flat_map(|water| water.foam_texture.iter().chain(water.ripple_texture.iter())),
            )
            .chain(
                self.terrain_layers
                    .iter()
                    .flat_map(|layers| &layers.layers)
                    .flat_map(|layer| {
                        std::iter::once(layer.voxel_surface.texture_id())
                            .chain(layer.normal_map.iter().map(|map| &map.texture))
                    }),
            )
    }

    /// Checks a product's or catalog's material. A material is trusted: its
    /// identities are the Engine's or the catalog's, taken as written. This
    /// refuses only a value that would put a NaN or an infinity into the
    /// shaded colour, which persists in temporal history and auto exposure
    /// after the product fixes it: any non-finite value, and a negative
    /// triplanar sharpness, stochastic tiling contrast or terrain layer
    /// contrast, each a power of a weight that can be 0 before the weights
    /// are normalized (`surface.wgsl`). Anything else it perceived is
    /// returned and drawn as given: the renderer picks the pipeline a water
    /// or reflecting material's blending allows, takes the first
    /// `MAX_TERRAIN_LAYERS`, and floors the water's scales.
    pub fn validate(&self) -> Result<Option<MaterialDescriptorError>, MaterialDescriptorError> {
        let mut perceived = None;
        let mut perceive = |error| {
            perceived.get_or_insert(error);
        };
        let finite = |values: &[f32]| values.iter().all(|value| value.is_finite());
        if !finite(&self.color) || !finite(&self.texture_tint) {
            return Err(MaterialDescriptorError::InvalidColor);
        }
        if !valid_color(self.color) || !valid_color(self.texture_tint) {
            perceive(MaterialDescriptorError::InvalidColor);
        }
        if !self.roughness.is_finite() {
            return Err(MaterialDescriptorError::InvalidRoughness);
        }
        if !(0.0..=1.0).contains(&self.roughness) {
            perceive(MaterialDescriptorError::InvalidRoughness);
        }
        if !self.metalness.is_finite() {
            return Err(MaterialDescriptorError::InvalidMetalness);
        }
        if self.metalness < 0.0 {
            perceive(MaterialDescriptorError::InvalidMetalness);
        }
        if let Some(map) = &self.occlusion_map {
            if !map.strength.is_finite() {
                return Err(MaterialDescriptorError::InvalidOcclusionStrength);
            }
            if !(0.0..=1.0).contains(&map.strength) {
                perceive(MaterialDescriptorError::InvalidOcclusionStrength);
            }
        }
        if let Some(triplanar) = self.triplanar {
            if !powers_a_zero_weight(triplanar.sharpness) {
                return Err(MaterialDescriptorError::InvalidTriplanar);
            }
            if triplanar.sharpness < 1.0 {
                perceive(MaterialDescriptorError::InvalidTriplanar);
            }
        }
        if let Some(wind) = self.wind {
            if !wind.bend.is_finite() || !wind.flutter.is_finite() {
                return Err(MaterialDescriptorError::InvalidWind);
            }
            if !wind.valid() {
                perceive(MaterialDescriptorError::InvalidWind);
            }
        }
        let blended = match &self.voxel_surface {
            Some(surface) => surface.alpha_mode == VoxelSurfaceAlphaModeDescriptor::Blend,
            None => self.alpha_mode == MaterialAlphaModeDescriptor::Blend,
        };
        if let Some(water) = &self.water {
            if !water.finite()
                || !blended
                || water.absorption_color.iter().any(|value| *value > 1.0)
            {
                return Err(MaterialDescriptorError::InvalidWater);
            }
            if !water.valid() {
                perceive(MaterialDescriptorError::InvalidWater);
            }
        }
        if !self.screen_reflection.is_finite() {
            return Err(MaterialDescriptorError::InvalidScreenReflection);
        }
        if self.screen_reflection != 0.0
            && (self.water.is_some() || !(0.0..=1.0).contains(&self.screen_reflection))
        {
            perceive(MaterialDescriptorError::InvalidScreenReflection);
        }
        if !self.refraction.is_finite() {
            return Err(MaterialDescriptorError::InvalidRefraction);
        }
        if self.refraction != 0.0
            && (self.water.is_some() || !(0.0..=1.0).contains(&self.refraction))
        {
            perceive(MaterialDescriptorError::InvalidRefraction);
        }
        if !finite(&self.shadow_transmission) {
            return Err(MaterialDescriptorError::InvalidShadowTransmission);
        }
        if self
            .shadow_transmission
            .iter()
            .any(|value| !(0.0..=1.0).contains(value))
        {
            perceive(MaterialDescriptorError::InvalidShadowTransmission);
        }
        if self
            .texture_transform
            .is_some_and(|transform| !finite(&transform.scale) || !finite(&transform.offset))
        {
            return Err(MaterialDescriptorError::InvalidTextureTransform);
        }
        if let Some(tiling) = self.stochastic_tiling {
            if !powers_a_zero_weight(tiling.contrast) {
                return Err(MaterialDescriptorError::InvalidStochasticTiling);
            }
            if tiling.contrast < 1.0 {
                perceive(MaterialDescriptorError::InvalidStochasticTiling);
            }
        }
        if let Some(shader) = &self.shader {
            if !shader.parameters.iter().all(|row| finite(row))
                || !shader.displacement_bound.is_finite()
            {
                return Err(MaterialDescriptorError::InvalidShader);
            }
            if shader.displacement_bound < 0.0 {
                perceive(MaterialDescriptorError::InvalidShader);
            }
        }
        if self
            .normal_map
            .as_ref()
            .is_some_and(|map| !map.scale.is_finite())
        {
            return Err(MaterialDescriptorError::InvalidNormalMap);
        }
        if !finite(&self.emission_color) || !self.emission_intensity.is_finite() {
            return Err(MaterialDescriptorError::InvalidEmission);
        }
        if !valid_color(self.emission_color) || self.emission_intensity < 0.0 {
            perceive(MaterialDescriptorError::InvalidEmission);
        }
        if let MaterialAlphaModeDescriptor::Mask { cutoff } = self.alpha_mode {
            if !cutoff.is_finite() {
                return Err(MaterialDescriptorError::InvalidAlphaCutoff);
            }
            if !(0.0..=1.0).contains(&cutoff) {
                perceive(MaterialDescriptorError::InvalidAlphaCutoff);
            }
        }
        if let Some(surface) = &self.voxel_surface {
            if let Some(error) = surface
                .validate()
                .map_err(MaterialDescriptorError::InvalidVoxelSurface)?
            {
                perceive(MaterialDescriptorError::InvalidVoxelSurface(error));
            }
            if self.texture.as_deref() != Some(surface.texture()) {
                perceive(MaterialDescriptorError::VoxelTextureMismatch);
            }
        }
        if let Some(layers) = &self.terrain_layers {
            if !powers_a_zero_weight(layers.contrast)
                || layers.layers.iter().any(|layer| {
                    layer
                        .normal_map
                        .as_ref()
                        .is_some_and(|map| !map.scale.is_finite())
                })
            {
                return Err(MaterialDescriptorError::InvalidTerrainLayers);
            }
            for layer in &layers.layers {
                if layer
                    .voxel_surface
                    .validate()
                    .map_err(|_| MaterialDescriptorError::InvalidTerrainLayers)?
                    .is_some()
                {
                    perceive(MaterialDescriptorError::InvalidTerrainLayers);
                }
            }
            if self.voxel_surface.is_none()
                || !(1..=MAX_MATERIAL_TERRAIN_LAYERS).contains(&layers.layers.len())
                || layers.contrast < 1.0
            {
                perceive(MaterialDescriptorError::InvalidTerrainLayers);
            }
        }
        Ok(perceived)
    }
}

/// A triplanar sharpness, tiling contrast or terrain layer contrast is
/// the power `surface.wgsl` raises a blend weight to before normalizing,
/// and a weight can be exactly 0: 0 to the power 0 or less (or a subnormal
/// power, which GPUs flush to 0) is NaN or infinite.
fn powers_a_zero_weight(power: f32) -> bool {
    power.is_finite() && power >= f32::MIN_POSITIVE
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MaterialDescriptorError {
    InvalidColor,
    InvalidRoughness,
    InvalidMetalness,
    /// An occlusion map's strength must be finite and within 0 to 1.
    InvalidOcclusionStrength,
    InvalidNormalMap,
    InvalidTriplanar,
    /// A wind bend and flutter must be finite and non-negative.
    InvalidWind,
    /// A water material must be blended (the water pipeline draws only in
    /// the blend pass), with finite values and an absorption colour of at
    /// most 1 (a deeper view raises it to a power).
    InvalidWater,
    /// A screen reflection's roughness must be within 0 to 1, and water
    /// takes none.
    InvalidScreenReflection,
    /// Thin glass refraction must be within 0 to 1, and water takes none.
    InvalidRefraction,
    /// Sun shadow transmission must be finite and within 0 to 1 per channel.
    InvalidShadowTransmission,
    InvalidTextureTransform,
    InvalidStochasticTiling,
    InvalidShader,
    InvalidEmission,
    InvalidAlphaCutoff,
    InvalidVoxelSurface(VoxelSurfaceDescriptorError),
    VoxelTextureMismatch,
    /// Terrain layers need a voxel surface material, 1 to 3 valid layers and
    /// a contrast of 1 or more.
    InvalidTerrainLayers,
}

/// One node's values for one material slot, over the slot's material. The
/// material's textures and maps stay as they are.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialInstanceParameters {
    /// Replaces the material's colour (for an embedded glTF material, its
    /// `baseColorFactor`). The base-colour texture still multiplies it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_color: Option<[f32; 4]>,
    /// Multiplies the colour, after `base_color`.
    pub texture_tint: [f32; 4],
    /// Replaces the material's emission (for an embedded glTF material, its
    /// `emissiveFactor` and emissive strength). The emissive texture still
    /// multiplies it. `None` keeps the material's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emission: Option<MaterialInstanceEmission>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialInstanceEmission {
    pub color: [f32; 3],
    pub intensity: f32,
}

impl MaterialInstanceParameters {
    /// Refuses a non-finite colour or emission, which reaches the shaded
    /// colour and persists in temporal history and auto exposure; returns a
    /// negative channel, an alpha over 1 or a negative emission intensity,
    /// drawn as given.
    pub fn validate(self) -> Result<Option<MaterialParametersError>, MaterialParametersError> {
        let colors = [Some(self.texture_tint), self.base_color]
            .into_iter()
            .flatten()
            .chain(
                self.emission
                    .map(|emission| [emission.color[0], emission.color[1], emission.color[2], 0.0]),
            );
        if !colors
            .clone()
            .all(|color| color.iter().all(|value| value.is_finite()))
        {
            return Err(MaterialParametersError::InvalidColor);
        }
        if self
            .emission
            .is_some_and(|emission| !emission.intensity.is_finite())
        {
            return Err(MaterialParametersError::InvalidEmissionIntensity);
        }
        if !colors.into_iter().all(valid_color) {
            return Ok(Some(MaterialParametersError::InvalidColor));
        }
        Ok(self
            .emission
            .is_some_and(|emission| emission.intensity < 0.0)
            .then_some(MaterialParametersError::InvalidEmissionIntensity))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialParametersError {
    InvalidColor,
    InvalidEmissionIntensity,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextureFilter {
    /// Nearest texels at every distance, from the base level only.
    #[default]
    Nearest,
    /// Linear texels up close, trilinear and anisotropic through mipmaps.
    Linear,
    /// Nearest texels up close, trilinear through mipmaps at a distance,
    /// without anisotropic filtering, which needs linear magnification.
    NearestMipmapped,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextureWrap {
    #[default]
    Clamp,
    Repeat,
}

/// Texture payload descriptors store encoded byte lengths as u32.
pub const MAX_TEXTURE_ENCODED_BYTES: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextureEncoding {
    PngRgba8,
    RawRgba8,
    Jpeg,
    Webp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextureColorSpace {
    Srgb,
    Linear,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum TexturePayloadSource {
    Inline { encoded_bytes: Vec<u8> },
    Resource { resource: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TexturePayloadDescriptor {
    pub encoding: TextureEncoding,
    pub color_space: TextureColorSpace,
    /// An opaque name for the bytes, taken as written: see [`crate::content_name`].
    pub identity: String,
    pub byte_length: u32,
    pub source: TexturePayloadSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TextureDescriptor {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub filter: TextureFilter,
    pub wrap: TextureWrap,
    /// An opaque name for the bytes, taken as written: see [`crate::content_name`].
    pub identity: Option<String>,
    pub version: u32,
    /// Omitted legacy descriptors retain their historical metadata-only,
    /// color-fallback meaning. New retained textures use this exact PNG source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<TexturePayloadDescriptor>,
    /// Decoded and uploaded off the thread that defines it: what samples it
    /// draws once it is ready (`render_wgpu`'s deferred preparation).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
}

impl TextureDescriptor {
    /// Admit exact encoded PNG bytes and derive every retained identity fact.
    ///
    /// The returned descriptor references the caller-owned content-addressed
    /// resource instead of cloning the bytes. Callers remain responsible for
    /// publishing those exact bytes and resolving the resource at the host
    /// boundary.
    pub fn admit_png_rgba8_resource(
        id: String,
        encoded_bytes: &[u8],
        filter: TextureFilter,
        wrap: TextureWrap,
        version: u32,
    ) -> Result<Self, String> {
        let dimensions = encoded_image_dimensions(TextureEncoding::PngRgba8, encoded_bytes)?;
        Ok(Self::png_rgba8_resource(
            id,
            format!("sha256:{:x}", Sha256::digest(encoded_bytes)),
            encoded_bytes.len() as u32,
            dimensions,
            filter,
            wrap,
            version,
        ))
    }

    /// A resource-backed RGBA8 PNG texture from the facts its admission
    /// established: the body's name, byte length and dimensions
    /// ([`encoded_image_dimensions`]).
    pub fn png_rgba8_resource(
        id: String,
        identity: String,
        byte_length: u32,
        dimensions: [u32; 2],
        filter: TextureFilter,
        wrap: TextureWrap,
        version: u32,
    ) -> Self {
        Self::encoded_resource(
            id,
            identity,
            byte_length,
            dimensions,
            TextureEncoding::PngRgba8,
            filter,
            wrap,
            version,
        )
    }

    /// A resource-backed texture with an explicit payload encoding (PNG, raw
    /// RGBA8, JPEG, or WebP) and caller-known dimensions/identity.
    #[allow(clippy::too_many_arguments)]
    pub fn encoded_resource(
        id: String,
        identity: String,
        byte_length: u32,
        [width, height]: [u32; 2],
        encoding: TextureEncoding,
        filter: TextureFilter,
        wrap: TextureWrap,
        version: u32,
    ) -> Self {
        let resource = format!("texture-resource/{}", crate::content_name(&identity));
        Self {
            id,
            width,
            height,
            filter,
            wrap,
            identity: Some(identity.clone()),
            version,
            payload: Some(TexturePayloadDescriptor {
                encoding,
                color_space: TextureColorSpace::Srgb,
                identity,
                byte_length,
                source: TexturePayloadSource::Resource { resource },
            }),
            deferred: false,
        }
    }
}

/// An encoded image's width and height, read from its header by the decoder
/// for its declared encoding; the image data is not read. A raw RGBA8 body
/// has no header: its size is stated beside it.
pub fn encoded_image_dimensions(
    encoding: TextureEncoding,
    bytes: &[u8],
) -> Result<[u32; 2], String> {
    match encoding {
        TextureEncoding::PngRgba8 => {
            let reader = png::Decoder::new(std::io::Cursor::new(bytes))
                .read_info()
                .map_err(|error| error.to_string())?;
            let info = reader.info();
            Ok([info.width, info.height])
        }
        TextureEncoding::Jpeg => {
            let mut decoder = jpeg_decoder::Decoder::new(bytes);
            decoder.read_info().map_err(|error| error.to_string())?;
            let info = decoder.info().ok_or("the JPEG states no frame")?;
            Ok([u32::from(info.width), u32::from(info.height)])
        }
        TextureEncoding::Webp => {
            let decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes))
                .map_err(|error| error.to_string())?;
            let (width, height) = decoder.dimensions();
            Ok([width, height])
        }
        TextureEncoding::RawRgba8 => Err("raw RGBA8 has no header".to_owned()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpriteFrameRect {
    pub frame: u32,
    /// Inclusive normalized minimum in decoded PNG image space. The image
    /// origin is its top-left, U increases right, and V increases down.
    pub uv_min: [f32; 2],
    /// Exclusive normalized maximum in the same top-left image space.
    pub uv_max: [f32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<[f32; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpriteAtlasDescriptor {
    pub id: String,
    pub texture: String,
    pub frames: Vec<SpriteFrameRect>,
}

impl SpriteAtlasDescriptor {
    /// Checks an atlas's frames. Refused: a rectangle or frame size that is
    /// not finite, which reaches the frame diffs a scene snapshot writes and
    /// cannot read back. What they ask for outside their range is returned
    /// and drawn as given: a rectangle outside the texture samples what it
    /// samples, an empty or mirrored one draws so, and a frame size not
    /// positive makes a degenerate quad. Its identities are the Engine's and
    /// the frames' presence its creator's, taken as written.
    pub fn validate(&self) -> Result<Option<SpriteAtlasError>, SpriteAtlasError> {
        if let Some(rect) = self.frames.iter().find(|rect| {
            !rect
                .uv_min
                .iter()
                .chain(&rect.uv_max)
                .chain(rect.size.iter().flatten())
                .all(|value| value.is_finite())
        }) {
            return Err(SpriteAtlasError::NotFinite { frame: rect.frame });
        }
        Ok(self.frames.iter().find_map(|rect| {
            if !rect
                .uv_min
                .iter()
                .chain(rect.uv_max.iter())
                .all(|value| (0.0..=1.0).contains(value))
            {
                return Some(SpriteAtlasError::UvOutOfRange { frame: rect.frame });
            }
            if !(rect.uv_max[0] > rect.uv_min[0] && rect.uv_max[1] > rect.uv_min[1]) {
                return Some(SpriteAtlasError::DegenerateRect { frame: rect.frame });
            }
            rect.size
                .is_some_and(|size| size.into_iter().any(|component| component <= 0.0))
                .then_some(SpriteAtlasError::InvalidFrameSize { frame: rect.frame })
        }))
    }

    /// A frame listed twice is its last rectangle.
    pub fn frame_rect(&self, frame: u32) -> Option<&SpriteFrameRect> {
        self.frames.iter().rfind(|rect| rect.frame == frame)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpriteAtlasError {
    NotFinite { frame: u32 },
    UvOutOfRange { frame: u32 },
    DegenerateRect { frame: u32 },
    InvalidFrameSize { frame: u32 },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpriteSizeMode {
    #[default]
    World,
    Pixel,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BillboardMode {
    None,
    #[default]
    Spherical,
    /// Upright, turned about world up toward the camera's position.
    Cylindrical,
    /// Upright, turned about world up against the camera's heading (its
    /// forward with the vertical part removed), the same for every sprite in
    /// the view: walking past it does not turn it, turning the view does.
    CylindricalView,
}

impl BillboardMode {
    /// Whether the sprite stands upright and turns only about world up.
    pub fn upright(self) -> bool {
        matches!(self, Self::Cylindrical | Self::CylindricalView)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpriteDepthPolicy {
    #[default]
    Default,
    DepthTestOff,
    DepthWriteOff,
}

/// How a sprite is fitted into a renderer-owned normalized viewport rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpriteViewportFit {
    Stretch,
    Contain,
}

/// Optional camera-relative screen placement for a sprite.
///
/// `minimum` is the lower-left corner and `size` is the positive extent, both
/// measured in CSS-viewport units. Values may overscan the viewport, which
/// clips normally. When present, the renderer owns final screen geometry; the
/// authored transform cannot offset the fitted rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpriteViewportPlacement {
    pub minimum: [f32; 2],
    pub size: [f32; 2],
    pub alignment: [f32; 2],
    pub fit: SpriteViewportFit,
}

impl SpriteViewportPlacement {
    /// Checks a placement. Refused: a value that is not finite, which
    /// reaches the frame diffs a scene snapshot cannot read back. An empty
    /// size or an alignment outside 0 to 1 is returned and drawn as given:
    /// the renderer only multiplies and divides by it, so the quad is
    /// degenerate or one the GPU drops.
    pub fn validate(&self) -> Result<Option<SpriteError>, SpriteError> {
        if !self
            .minimum
            .iter()
            .chain(self.size.iter())
            .chain(self.alignment.iter())
            .all(|value| value.is_finite())
        {
            return Err(SpriteError::InvalidViewportPlacement);
        }
        let in_range = self.size.iter().all(|value| *value > 0.0)
            && self
                .alignment
                .iter()
                .all(|value| (0.0..=1.0).contains(value));
        Ok((!in_range).then_some(SpriteError::InvalidViewportPlacement))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpriteShading {
    #[default]
    Unlit,
    Lit,
    Shadowed,
    Custom,
}

impl SpriteShading {
    pub const fn is_implemented(self) -> bool {
        !matches!(self, Self::Custom)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpriteLightingMode {
    #[default]
    Unlit,
    AuthoredNormal,
    AuthoredDepth,
    DerivedGradient,
    Synthetic,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SpriteAlphaMode {
    Opaque,
    Mask {
        cutoff: f32,
    },
    #[default]
    Blend,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpriteShadowPolicy {
    #[default]
    None,
    Cast,
    Receive,
    CastAndReceive,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpriteMaterialDescriptor {
    pub lighting: SpriteLightingMode,
    pub normal_texture: Option<String>,
    pub depth_texture: Option<String>,
    pub normal_strength: f32,
    pub normal_bias: f32,
    pub alpha: SpriteAlphaMode,
    pub shadow: SpriteShadowPolicy,
    /// How a blended sprite's colour reaches the frame.
    #[serde(default)]
    pub blend: SpriteBlendMode,
    /// Metres over which a blended sprite fades out as it nears the opaque
    /// world behind it; 0 keeps the hard depth edge.
    #[serde(default)]
    pub softness_metres: f32,
    /// A texture whose alpha says where the sprite's tint colour applies:
    /// sampled at the colour texture's uv, so it has the colour texture's
    /// layout. Where it is clear the colour stays untinted; the tint's alpha
    /// applies everywhere. None tints the whole sprite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint_mask: Option<String>,
    /// Light the sprite gives off, linear RGB, times `emission_intensity` and
    /// the emission map: added after its lighting, whatever its mode, and
    /// masked by its alpha.
    #[serde(default)]
    pub emission_color: [f32; 3],
    /// May exceed 1, so the sprite blooms. `UpdateSprite` changes it on a
    /// retained sprite.
    #[serde(default)]
    pub emission_intensity: f32,
    /// A texture saying where and in what colour the sprite emits, by colour
    /// times alpha: sampled at the colour texture's uv, so it has the colour
    /// texture's layout. None emits over the whole sprite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emission_map: Option<String>,
    /// How far the sprite's top leans per metre of its height at unit wind
    /// (`SetWind`), as a material's bend does: its bottom row stays planted.
    /// 0 keeps it out of the wind.
    #[serde(default)]
    pub wind_bend: f32,
    /// Lean in whole texels, row by row, along the sprite's own width, for
    /// nearest-filtered pixel art.
    #[serde(default)]
    pub wind_whole_texels: bool,
    /// The share of its own facing an upright sprite (`Cylindrical`,
    /// `CylindricalView`) keeps: 0 turns it all the way to the view, 1 keeps
    /// its node's facing, between turns it that share of the way short. The
    /// turn is measured the short way round the quad's plane, so the sprite
    /// shows its front and stays within `authored_facing * 90` degrees of the
    /// full turn.
    #[serde(default)]
    pub authored_facing: f32,
}

/// How a blended sprite's colour reaches the frame: over what is behind it
/// by its alpha, or added to it (premultiplied by its alpha) for glows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpriteBlendMode {
    #[default]
    Alpha,
    Additive,
}

impl Default for SpriteMaterialDescriptor {
    fn default() -> Self {
        Self {
            lighting: SpriteLightingMode::Unlit,
            normal_texture: None,
            depth_texture: None,
            normal_strength: 1.0,
            normal_bias: 0.0,
            alpha: SpriteAlphaMode::Blend,
            shadow: SpriteShadowPolicy::None,
            blend: SpriteBlendMode::Alpha,
            softness_metres: 0.0,
            tint_mask: None,
            emission_color: [0.0; 3],
            emission_intensity: 0.0,
            emission_map: None,
            wind_bend: 0.0,
            wind_whole_texels: false,
            authored_facing: 0.0,
        }
    }
}

impl SpriteMaterialDescriptor {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// Whether the two materials differ in more than their emission
    /// intensity, the one thing a retained sprite changes in place.
    pub fn differs_beyond_emission_intensity(&self, other: &Self) -> bool {
        self != other
            && *self
                != Self {
                    emission_intensity: self.emission_intensity,
                    ..other.clone()
                }
    }

    /// Checks a sprite material. Refused: a non-finite normal strength,
    /// normal bias, softness, emission or authored facing, each of which
    /// reaches the shaded colour (the lighting, the soft fade's alpha, the
    /// emitted light, the upright facing's normal), which persists in
    /// temporal history and auto exposure. Anything else it perceived is
    /// returned and drawn as given: a negative strength, softness or
    /// emission, a bias outside -1 to 1, a facing outside 0 to 1, a negative
    /// wind bend (it only leans vertices), an alpha cutoff outside 0 to 1
    /// (it is only compared), and detail
    /// textures the lighting mode does not read, or lacks (lit without
    /// them). Its texture identities are the Engine's.
    pub fn validate(&self) -> Result<Option<SpriteMaterialError>, SpriteMaterialError> {
        let mut perceived = None;
        let mut perceive = |error| {
            perceived.get_or_insert(error);
        };
        if !self.normal_strength.is_finite() {
            return Err(SpriteMaterialError::InvalidNormalStrength);
        }
        if self.normal_strength < 0.0 {
            perceive(SpriteMaterialError::InvalidNormalStrength);
        }
        if !self.normal_bias.is_finite() {
            return Err(SpriteMaterialError::InvalidNormalBias);
        }
        if !(-1.0..=1.0).contains(&self.normal_bias) {
            perceive(SpriteMaterialError::InvalidNormalBias);
        }
        if !self.softness_metres.is_finite() {
            return Err(SpriteMaterialError::InvalidSoftness);
        }
        if self.softness_metres < 0.0 {
            perceive(SpriteMaterialError::InvalidSoftness);
        }
        if !self.emission_color.iter().all(|value| value.is_finite())
            || !self.emission_intensity.is_finite()
        {
            return Err(SpriteMaterialError::InvalidEmission);
        }
        if !valid_color(self.emission_color) || self.emission_intensity < 0.0 {
            perceive(SpriteMaterialError::InvalidEmission);
        }
        // Any non-finite value reaches the frame diffs a scene snapshot
        // cannot read back.
        if !self.wind_bend.is_finite() {
            return Err(SpriteMaterialError::InvalidWindBend);
        }
        if self.wind_bend < 0.0 {
            perceive(SpriteMaterialError::InvalidWindBend);
        }
        if !self.authored_facing.is_finite() {
            return Err(SpriteMaterialError::InvalidAuthoredFacing);
        }
        if !(0.0..=1.0).contains(&self.authored_facing) {
            perceive(SpriteMaterialError::InvalidAuthoredFacing);
        }
        if let SpriteAlphaMode::Mask { cutoff } = self.alpha {
            if !cutoff.is_finite() {
                return Err(SpriteMaterialError::InvalidAlphaCutoff);
            }
            if !(0.0..=1.0).contains(&cutoff) {
                perceive(SpriteMaterialError::InvalidAlphaCutoff);
            }
        }
        let references_match = match self.lighting {
            SpriteLightingMode::AuthoredNormal => {
                self.normal_texture.is_some() && self.depth_texture.is_none()
            }
            SpriteLightingMode::AuthoredDepth => {
                self.normal_texture.is_none() && self.depth_texture.is_some()
            }
            SpriteLightingMode::Unlit
            | SpriteLightingMode::DerivedGradient
            | SpriteLightingMode::Synthetic => {
                self.normal_texture.is_none() && self.depth_texture.is_none()
            }
        };
        if !references_match {
            perceive(SpriteMaterialError::TextureModeMismatch);
        }
        Ok(perceived)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SpriteMaterialError {
    TextureModeMismatch,
    InvalidNormalStrength,
    InvalidNormalBias,
    InvalidAlphaCutoff,
    InvalidSoftness,
    InvalidEmission,
    InvalidWindBend,
    InvalidAuthoredFacing,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpriteAttachment {
    pub source_entity: Option<u64>,
    pub source_scene_node: Option<u64>,
    pub attachment_point: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpriteInstanceDescriptor {
    pub asset: String,
    pub frame: u32,
    pub pivot: [f32; 2],
    pub size: [f32; 2],
    pub size_mode: SpriteSizeMode,
    pub billboard: BillboardMode,
    pub tint: [f32; 4],
    pub render_order: i32,
    pub depth: SpriteDepthPolicy,
    #[serde(default)]
    pub layer: RenderLayer,
    #[serde(default)]
    pub viewport_placement: Option<SpriteViewportPlacement>,
    pub shading: SpriteShading,
    #[serde(default)]
    pub material: SpriteMaterialDescriptor,
    pub visible: bool,
    pub transform: Transform,
    pub attachment: SpriteAttachment,
    pub metadata: RenderMetadata,
}

impl SpriteInstanceDescriptor {
    /// Checks a sprite. Refused: a non-finite tint channel, which reaches
    /// the shaded colour; a non-finite pivot or size, which reach the frame
    /// diffs a scene snapshot cannot read back; and what its material and
    /// viewport placement refuse. Anything else it perceived is returned and
    /// drawn as given: a pivot outside 0 to 1, a size not positive (a
    /// degenerate quad), a negative tint channel or an alpha over 1, its
    /// material's and its viewport placement's. Its asset and attachment
    /// are the Engine's.
    pub fn validate(&self) -> Result<Option<SpriteError>, SpriteError> {
        if !self.tint.iter().all(|value| value.is_finite()) {
            return Err(SpriteError::InvalidTint);
        }
        if !self.pivot.iter().all(|value| value.is_finite()) {
            return Err(SpriteError::PivotOutOfRange { pivot: self.pivot });
        }
        if !self.size.iter().all(|value| value.is_finite()) {
            return Err(SpriteError::NonPositiveSize { size: self.size });
        }
        let material = self.material.validate().map_err(SpriteError::Material)?;
        let placement = self
            .viewport_placement
            .map(|placement| placement.validate())
            .transpose()?
            .flatten();
        if !self.pivot.iter().all(|value| (0.0..=1.0).contains(value)) {
            return Ok(Some(SpriteError::PivotOutOfRange { pivot: self.pivot }));
        }
        if !self.size.iter().all(|value| *value > 0.0) {
            return Ok(Some(SpriteError::NonPositiveSize { size: self.size }));
        }
        if !valid_color(self.tint) {
            return Ok(Some(SpriteError::InvalidTint));
        }
        if let Some(material) = material {
            return Ok(Some(SpriteError::Material(material)));
        }
        Ok(placement)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SpriteError {
    PivotOutOfRange { pivot: [f32; 2] },
    NonPositiveSize { size: [f32; 2] },
    InvalidTint,
    InvalidViewportPlacement,
    Material(SpriteMaterialError),
}

/// A colour within its documented range: each channel finite and not
/// negative, with no upper bound, as an HDR tint is a look, and an alpha
/// (the fourth channel) within 0 to 1, as blending takes `1 - alpha`. A
/// NaN channel reaches the shaded colour and persists in temporal history
/// and auto exposure, so callers refuse a non-finite colour; a negative
/// channel or an alpha over 1 is drawn as given.
pub fn valid_color<const N: usize>(values: [f32; N]) -> bool {
    values.iter().enumerate().all(|(channel, value)| {
        value.is_finite() && *value >= 0.0 && (channel < 3 || *value <= 1.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHECKER_PNG: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 244, 34, 127, 138, 0, 0, 0, 15, 73, 68, 65, 84, 120, 156, 99, 248, 207, 0, 68,
        255, 25, 26, 0, 16, 121, 3, 126, 153, 113, 48, 89, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96,
        130,
    ];
    const CHECKER_HASH: &str =
        "sha256:a58d5395a03945e56638dba7ae6158b2fdaf013610a798c059a6d88231a052ae";

    #[test]
    fn asset_ids_carry_their_kind_prefix() {
        assert_eq!(
            validate_asset_id("mesh/crate", RenderAssetKind::StaticMesh),
            Ok(())
        );
        assert!(matches!(
            validate_asset_id("mesh/crate", RenderAssetKind::Texture),
            Err(RenderAssetError::WrongKind { .. })
        ));
    }

    #[test]
    fn a_repeated_atlas_frame_is_its_last_rectangle() {
        let rect = |u: f32| SpriteFrameRect {
            frame: 0,
            uv_min: [u, 0.0],
            uv_max: [u + 0.5, 1.0],
            size: None,
        };
        let atlas = SpriteAtlasDescriptor {
            id: "sprite-sheet/sparks".to_string(),
            texture: "texture/sparks".to_string(),
            frames: vec![rect(0.0), rect(0.5)],
        };
        assert_eq!(atlas.validate(), Ok(None));
        assert_eq!(atlas.frame_rect(0), Some(&rect(0.5)));
    }

    #[test]
    fn sprite_material_modes_bind_only_their_bounded_texture_roles() {
        let authored = SpriteMaterialDescriptor {
            lighting: SpriteLightingMode::AuthoredNormal,
            normal_texture: Some("texture/sprite-normal".to_string()),
            depth_texture: None,
            normal_strength: 1.5,
            normal_bias: 0.1,
            alpha: SpriteAlphaMode::Mask { cutoff: 0.45 },
            shadow: SpriteShadowPolicy::CastAndReceive,
            blend: SpriteBlendMode::Alpha,
            softness_metres: 0.0,
            tint_mask: Some("texture/sprite-tint-mask".to_string()),
            emission_color: [1.0, 0.6, 0.2],
            emission_intensity: 2.0,
            emission_map: Some("texture/sprite-emission".to_string()),
            wind_bend: 0.0,
            wind_whole_texels: false,
            authored_facing: 0.5,
        };
        assert_eq!(authored.validate(), Ok(None));

        // Drawn as given: the lighting reads only the texture its mode names.
        assert_eq!(
            SpriteMaterialDescriptor {
                depth_texture: Some("texture/depth".to_string()),
                ..authored.clone()
            }
            .validate(),
            Ok(Some(SpriteMaterialError::TextureModeMismatch))
        );
        assert_eq!(
            SpriteMaterialDescriptor {
                normal_strength: 6.0,
                ..authored.clone()
            }
            .validate(),
            Ok(None)
        );
        assert_eq!(
            SpriteMaterialDescriptor {
                normal_strength: -1.0,
                ..authored.clone()
            }
            .validate(),
            Ok(Some(SpriteMaterialError::InvalidNormalStrength))
        );
        assert_eq!(
            SpriteMaterialDescriptor {
                normal_strength: f32::NAN,
                ..authored
            }
            .validate(),
            Err(SpriteMaterialError::InvalidNormalStrength)
        );
        assert!(SpriteMaterialDescriptor::default().is_default());
    }

    #[test]
    fn atlas_validation_perceives_non_positive_and_refuses_non_finite_frame_sizes() {
        for invalid_size in [
            [0.0, 1.0],
            [-1.0, 1.0],
            [f32::NAN, 1.0],
            [f32::INFINITY, 1.0],
            [1.0, f32::NEG_INFINITY],
        ] {
            let atlas = SpriteAtlasDescriptor {
                id: "sprite-sheet/sparks".to_string(),
                texture: "texture/sparks".to_string(),
                frames: vec![SpriteFrameRect {
                    frame: 7,
                    uv_min: [0.0, 0.0],
                    uv_max: [1.0, 1.0],
                    size: Some(invalid_size),
                }],
            };
            let expected = if invalid_size.iter().all(|value| value.is_finite()) {
                Ok(Some(SpriteAtlasError::InvalidFrameSize { frame: 7 }))
            } else {
                Err(SpriteAtlasError::NotFinite { frame: 7 })
            };
            assert_eq!(atlas.validate(), expected);
        }
    }

    #[test]
    fn png_resource_admission_derives_dimensions_hash_and_resource_identity() {
        let admitted = TextureDescriptor::admit_png_rgba8_resource(
            "texture/checker".to_string(),
            CHECKER_PNG,
            TextureFilter::Linear,
            TextureWrap::Clamp,
            3,
        )
        .expect("admit checked PNG");
        assert_eq!([admitted.width, admitted.height], [2, 1]);
        assert_eq!(admitted.identity.as_deref(), Some(CHECKER_HASH));
        assert_eq!(admitted.version, 3);
        assert!(matches!(
            admitted.payload.as_ref().map(|payload| &payload.source),
            Some(TexturePayloadSource::Resource { resource })
                if resource == &format!("texture-resource/{}", &CHECKER_HASH[7..])
        ));
    }

    /// 3x2 images: a lossless WebP, and a baseline JPEG's start, frame header
    /// and end without its tables or scan.
    const WEBP_3X2: &[u8] = &[
        0x52, 0x49, 0x46, 0x46, 0x1e, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50, 0x56, 0x50, 0x38,
        0x4c, 0x11, 0x00, 0x00, 0x00, 0x2f, 0x02, 0x40, 0x00, 0x00, 0x07, 0x50, 0x8f, 0x22, 0x17,
        0xa5, 0xff, 0x81, 0x88, 0xe8, 0x7f, 0x00, 0x00,
    ];
    const JPEG_3X2_HEADER: &[u8] = &[
        0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x02, 0x00, 0x03, 0x03, 0x01, 0x22, 0x00,
        0x02, 0x11, 0x01, 0x03, 0x11, 0x01, 0xff, 0xd9,
    ];

    #[test]
    fn encoded_image_dimensions_read_the_declared_decoders_header() {
        assert_eq!(
            encoded_image_dimensions(TextureEncoding::PngRgba8, CHECKER_PNG),
            Ok([2, 1])
        );
        // The header only: damaged image data is the renderer decoder's to
        // report when it realizes the texture.
        let mut damaged = CHECKER_PNG.to_vec();
        damaged[45] ^= 1;
        assert_eq!(
            encoded_image_dimensions(TextureEncoding::PngRgba8, &damaged),
            Ok([2, 1])
        );
        assert_eq!(
            encoded_image_dimensions(TextureEncoding::Webp, WEBP_3X2),
            Ok([3, 2])
        );
        assert_eq!(
            encoded_image_dimensions(TextureEncoding::Jpeg, JPEG_3X2_HEADER),
            Ok([3, 2])
        );
        // The declared encoding picks the decoder: a WebP declared as PNG is
        // not read as WebP.
        assert!(encoded_image_dimensions(TextureEncoding::PngRgba8, WEBP_3X2).is_err());
        assert!(encoded_image_dimensions(TextureEncoding::RawRgba8, CHECKER_PNG).is_err());
    }

    #[test]
    fn voxel_surface_material_border_is_strict_and_legacy_omission_is_exact() {
        let surface = VoxelSurfaceDescriptor {
            schema_version: 1,
            filter: TextureFilter::Linear,
            wrap: TextureWrap::Clamp,
            alpha_mode: VoxelSurfaceAlphaModeDescriptor::Mask { cutoff: 0.5 },
            mapping: VoxelSurfaceMappingDescriptor::Atlas {
                atlas: "sprite-sheet/voxel-surfaces".to_string(),
                atlas_version: 2,
                atlas_identity: "bb02".to_string(),
                texture: "texture/voxel-surfaces".to_string(),
                texture_version: 3,
                texture_identity: "aa03".to_string(),
                region: VoxelAtlasRegionDescriptor {
                    id: "stone".to_string(),
                    content_min: [2, 2],
                    content_extent: [28, 28],
                    padding: VoxelAtlasPaddingDescriptor {
                        left: 1,
                        right: 1,
                        bottom: 1,
                        top: 1,
                    },
                    inset: "halfTexel".to_string(),
                },
                tile_scale_cells: [1.0, 2.0],
                tile_origin_cells: [-4.0, 8.0],
            },
        };
        assert_eq!(surface.validate(), Ok(None));
        // A cutoff outside 0 to 1 is drawn as given, and round-trips through
        // the JSON a scene snapshot writes; a non-finite one would be written
        // as null and not read back, so it is refused.
        let mut uncut = surface.clone();
        uncut.alpha_mode = VoxelSurfaceAlphaModeDescriptor::Mask { cutoff: 1.5 };
        assert_eq!(
            uncut.validate(),
            Ok(Some(VoxelSurfaceDescriptorError::InvalidAlphaCutoff))
        );
        assert_eq!(
            serde_json::from_str::<VoxelSurfaceDescriptor>(&serde_json::to_string(&uncut).unwrap())
                .unwrap(),
            uncut
        );
        for cutoff in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            uncut.alpha_mode = VoxelSurfaceAlphaModeDescriptor::Mask { cutoff };
            assert_eq!(
                uncut.validate(),
                Err(VoxelSurfaceDescriptorError::InvalidAlphaCutoff),
                "{cutoff}"
            );
            assert!(
                serde_json::from_str::<VoxelSurfaceDescriptor>(
                    &serde_json::to_string(&uncut).unwrap()
                )
                .is_err(),
                "{cutoff}"
            );
        }
        let material = RenderMaterialDescriptor {
            texture: Some("texture/voxel-surfaces".to_string()),
            uv_strategy: MaterialUvStrategy::Atlas,
            alpha_mode: Default::default(),
            voxel_surface: Some(surface.clone()),
            ..RenderMaterialDescriptor::plain("material/stone")
        };
        assert_eq!(material.validate(), Ok(None));
        let material_json = serde_json::to_string(&material).unwrap();
        assert!(material_json.contains("\"textureIdentity\":\"aa03\""));
        assert!(material_json.contains("\"tileScaleCells\":[1.0,2.0]"));
        assert!(!material_json.contains("texture_identity"));
        assert_eq!(
            serde_json::from_str::<RenderMaterialDescriptor>(&material_json).unwrap(),
            material
        );

        // A zero tile scale divides texture space and a non-finite origin
        // offsets it; a fine scale is drawn as given.
        let tiled = |scale: [f32; 2], origin: [f32; 2]| {
            let mut tiled = surface.clone();
            if let VoxelSurfaceMappingDescriptor::Atlas {
                tile_scale_cells,
                tile_origin_cells,
                ..
            } = &mut tiled.mapping
            {
                *tile_scale_cells = scale;
                *tile_origin_cells = origin;
            }
            tiled.validate()
        };
        assert_eq!(
            tiled([0.0, 1.0], [0.0; 2]),
            Err(VoxelSurfaceDescriptorError::InvalidTileScale)
        );
        assert_eq!(
            tiled([1e-3, 1.0], [0.0; 2]),
            Ok(Some(VoxelSurfaceDescriptorError::InvalidTileScale))
        );
        assert_eq!(
            tiled([1.0; 2], [f32::NAN, 0.0]),
            Err(VoxelSurfaceDescriptorError::InvalidTileOrigin)
        );

        // A terrain layer contrast of 0 raises an absent layer's 0 weight
        // to the power 0; any layer count and a soft contrast are drawn.
        let layered = |count: usize, contrast: f32| {
            RenderMaterialDescriptor {
                terrain_layers: Some(MaterialTerrainLayersDescriptor {
                    layers: vec![
                        MaterialTerrainLayerDescriptor {
                            voxel_surface: surface.clone(),
                            normal_map: None,
                            color: None,
                            roughness: None
                        };
                        count
                    ],
                    contrast,
                }),
                ..material.clone()
            }
            .validate()
        };
        assert_eq!(layered(2, 4.0), Ok(None));
        for (count, contrast) in [(0, 4.0), (40, 4.0), (2, 0.5)] {
            assert_eq!(
                layered(count, contrast),
                Ok(Some(MaterialDescriptorError::InvalidTerrainLayers)),
                "{count} layers at {contrast}"
            );
        }
        assert_eq!(
            layered(2, 0.0),
            Err(MaterialDescriptorError::InvalidTerrainLayers)
        );

        // A linear region with no padding, or more than any atlas needs,
        // only changes how its edges blend.
        let mut padding = surface;
        if let VoxelSurfaceMappingDescriptor::Atlas { region, .. } = &mut padding.mapping {
            region.padding.left = 0;
            region.padding.top = 64;
        }
        assert_eq!(padding.validate(), Ok(None));

        let legacy = RenderMaterialDescriptor {
            voxel_surface: None,
            normal_map: None,
            triplanar: None,
            ..material
        };
        let encoded = serde_json::to_string(&legacy).unwrap();
        assert!(!encoded.contains("voxelSurface"));
        assert_eq!(
            serde_json::from_str::<RenderMaterialDescriptor>(&encoded).unwrap(),
            legacy
        );
    }

    #[test]
    fn generic_material_alpha_and_sidedness_are_explicit_and_bounded() {
        let material = RenderMaterialDescriptor {
            alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
            double_sided: true,
            ..RenderMaterialDescriptor::plain("material/generic-alpha-test")
        };
        assert_eq!(material.validate(), Ok(None));
        let encoded = serde_json::to_string(&material).unwrap();
        assert!(encoded.contains("\"alphaMode\":{\"kind\":\"mask\",\"cutoff\":0.5}"));
        assert!(encoded.contains("\"doubleSided\":true"));

        let mut reflecting = material.clone();
        reflecting.screen_reflection = 0.3;
        assert_eq!(reflecting.validate(), Ok(None));
        reflecting.alpha_mode = MaterialAlphaModeDescriptor::Blend;
        assert_eq!(reflecting.validate(), Ok(None));
        reflecting.screen_reflection = 1.5;
        assert_eq!(
            reflecting.validate(),
            Ok(Some(MaterialDescriptorError::InvalidScreenReflection))
        );
        let non_finite = RenderMaterialDescriptor {
            screen_reflection: f32::NAN,
            ..material.clone()
        };
        assert_eq!(
            non_finite.validate(),
            Err(MaterialDescriptorError::InvalidScreenReflection)
        );

        let mut glass = material.clone();
        glass.alpha_mode = MaterialAlphaModeDescriptor::Blend;
        glass.refraction = 0.6;
        glass.shadow_transmission = [0.9, 0.2, 0.2];
        assert_eq!(glass.validate(), Ok(None));
        glass.refraction = 1.5;
        assert_eq!(
            glass.validate(),
            Ok(Some(MaterialDescriptorError::InvalidRefraction))
        );
        glass.refraction = f32::NAN;
        assert_eq!(
            glass.validate(),
            Err(MaterialDescriptorError::InvalidRefraction)
        );
        glass.refraction = 0.5;
        glass.shadow_transmission = [1.2, 0.0, 0.0];
        assert_eq!(
            glass.validate(),
            Ok(Some(MaterialDescriptorError::InvalidShadowTransmission))
        );
        glass.shadow_transmission = [f32::INFINITY, 0.0, 0.0];
        assert_eq!(
            glass.validate(),
            Err(MaterialDescriptorError::InvalidShadowTransmission)
        );

        let mut perceived = material.clone();
        perceived.alpha_mode = MaterialAlphaModeDescriptor::Mask { cutoff: 1.5 };
        assert_eq!(
            perceived.validate(),
            Ok(Some(MaterialDescriptorError::InvalidAlphaCutoff))
        );
        // A non-finite cutoff reaches the frame diffs, which a scene snapshot
        // writes as null and cannot read back.
        for cutoff in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut uncut = material.clone();
            uncut.alpha_mode = MaterialAlphaModeDescriptor::Mask { cutoff };
            assert_eq!(
                uncut.validate(),
                Err(MaterialDescriptorError::InvalidAlphaCutoff),
                "{cutoff}"
            );
        }
        for (sharpness, expected) in [
            (0.5, Ok(Some(MaterialDescriptorError::InvalidTriplanar))),
            (0.0, Err(MaterialDescriptorError::InvalidTriplanar)),
            (-1.0, Err(MaterialDescriptorError::InvalidTriplanar)),
        ] {
            let triplanar = RenderMaterialDescriptor {
                triplanar: Some(MaterialTriplanarDescriptor { sharpness }),
                ..material.clone()
            };
            assert_eq!(triplanar.validate(), expected, "{sharpness}");
        }
        // Water draws only in the blend pass, and an absorption colour over
        // 1 raised to a deep view's power overflows.
        let water = |alpha_mode, absorption: f32| {
            let water: MaterialWaterDescriptor = serde_json::from_value(serde_json::json!({
                "shallowColor": [0.1, 0.3, 0.4],
                "deepColor": [0.0, 0.1, 0.2],
                "depthScale": 4.0,
                "shorelineWidth": 0.5,
                "foamThreshold": 0.5,
                "foamScroll": [0.0, 0.0],
                "normalScrollA": [0.0, 0.0],
                "normalScrollB": [0.0, 0.0],
                "waveScale": 1.0,
                "absorptionColor": [absorption, 0.5, 0.5],
                "absorptionDistance": 1.0,
            }))
            .unwrap();
            RenderMaterialDescriptor {
                alpha_mode,
                water: Some(water),
                ..material.clone()
            }
            .validate()
        };
        assert_eq!(water(MaterialAlphaModeDescriptor::Blend, 0.5), Ok(None));
        assert_eq!(
            water(MaterialAlphaModeDescriptor::Opaque, 0.5),
            Err(MaterialDescriptorError::InvalidWater)
        );
        assert_eq!(
            water(MaterialAlphaModeDescriptor::Blend, 2.0),
            Err(MaterialDescriptorError::InvalidWater)
        );
        let rough = RenderMaterialDescriptor {
            roughness: 1.5,
            color: [-1.0, 0.5, 0.5, 2.0],
            ..material
        };
        assert_eq!(
            rough.validate(),
            Ok(Some(MaterialDescriptorError::InvalidColor))
        );
    }
}
