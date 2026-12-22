use core_assets::{AssetHash, AssetReference};
use serde::Deserialize;

use crate::decode::{optional_reference, reference, rgba};

/// Authority-relevant occupancy classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StructuralClass {
    Decorative,
    Solid,
    Structural,
}

/// What a material means to collision and occupancy. It has no visual fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MaterialAuthority {
    pub solid: bool,
    pub collidable: bool,
    pub occludes: bool,
    pub structural_class: StructuralClass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UvStrategy {
    Flat,
    Planar,
    Atlas,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextureFilter {
    #[default]
    Nearest,
    Linear,
    NearestMipmapped,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextureWrap {
    Clamp,
    #[default]
    Repeat,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TextureDefinition {
    pub width: u32,
    pub height: u32,
    pub filter: TextureFilter,
    pub wrap: TextureWrap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AtlasPadding {
    pub left: u16,
    pub right: u16,
    pub bottom: u16,
    pub top: u16,
}

impl AtlasPadding {
    pub const ZERO: Self = Self {
        left: 0,
        right: 0,
        bottom: 0,
        top: 0,
    };

    pub const ONE: Self = Self {
        left: 1,
        right: 1,
        bottom: 1,
        top: 1,
    };
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AtlasInset {
    #[default]
    HalfTexel,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AtlasRegionDefinition {
    pub id: String,
    pub content_min: [u32; 2],
    pub content_extent: [u32; 2],
    pub padding: AtlasPadding,
    pub inset: AtlasInset,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoxelAtlasDefinition {
    pub schema_version: u32,
    #[serde(deserialize_with = "reference")]
    pub texture: AssetReference,
    pub regions: Vec<AtlasRegionDefinition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields, rename_all = "camelCase")]
pub enum VoxelAlphaMode {
    Opaque,
    Mask { cutoff: f32 },
    Blend,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "kind",
    deny_unknown_fields,
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum VoxelSurfaceMapping {
    Repeat {
        #[serde(deserialize_with = "reference")]
        texture: AssetReference,
        tile_scale_cells: [f32; 2],
        tile_origin_cells: [f32; 2],
    },
    Atlas {
        #[serde(deserialize_with = "reference")]
        atlas: AssetReference,
        region: String,
        tile_scale_cells: [f32; 2],
        tile_origin_cells: [f32; 2],
    },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoxelSurfaceBinding {
    pub schema_version: u32,
    pub mapping: VoxelSurfaceMapping,
    pub alpha_mode: VoxelAlphaMode,
}

/// The authored references with the version and content hash of the entries
/// they resolved to.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedVoxelSurfaceMapping {
    Repeat {
        texture: AssetReference,
        texture_version: u32,
        texture_hash: Option<AssetHash>,
        tile_scale_cells: [f32; 2],
        tile_origin_cells: [f32; 2],
    },
    Atlas {
        atlas: AssetReference,
        atlas_version: u32,
        atlas_hash: Option<AssetHash>,
        texture: AssetReference,
        texture_version: u32,
        texture_hash: Option<AssetHash>,
        region: AtlasRegionDefinition,
        tile_scale_cells: [f32; 2],
        tile_origin_cells: [f32; 2],
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedVoxelSurface {
    pub schema_version: u32,
    pub filter: TextureFilter,
    pub wrap: TextureWrap,
    pub alpha_mode: VoxelAlphaMode,
    pub mapping: ResolvedVoxelSurfaceMapping,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoxelSurfaceResolutionError {
    MissingAsset,
    StaleReference,
    MissingTextureDefinition,
    MissingAtlasDefinition,
    MissingAtlasRegion,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const WHITE: Self = Self {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
}

/// Renderer-facing material data. It deliberately contains no authority flags.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MaterialStyle {
    #[serde(deserialize_with = "rgba")]
    pub color: Rgba,
    #[serde(default, deserialize_with = "optional_reference")]
    pub texture: Option<AssetReference>,
    pub roughness: f32,
    #[serde(deserialize_with = "rgba")]
    pub texture_tint: Rgba,
    #[serde(deserialize_with = "rgba")]
    pub emission_color: Rgba,
    pub emissive: f32,
    pub uv_strategy: UvStrategy,
    pub voxel_surface: Option<VoxelSurfaceBinding>,
}

impl MaterialStyle {
    pub fn flat(color: Rgba) -> Self {
        Self {
            color,
            texture: None,
            roughness: 1.0,
            texture_tint: Rgba::WHITE,
            emission_color: color,
            emissive: 0.0,
            uv_strategy: UvStrategy::Flat,
            voxel_surface: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MaterialDefinition {
    pub authority: MaterialAuthority,
    pub style: MaterialStyle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderMaterial {
    pub color: Rgba,
    pub texture: Option<AssetReference>,
    pub roughness: f32,
    pub texture_tint: Rgba,
    pub emission_color: Rgba,
    pub emissive: f32,
    pub uv_strategy: UvStrategy,
    pub voxel_surface: Option<ResolvedVoxelSurface>,
}

impl MaterialDefinition {
    pub fn render_projection(&self) -> RenderMaterial {
        RenderMaterial {
            color: self.style.color,
            texture: self.style.texture.clone(),
            roughness: self.style.roughness,
            texture_tint: self.style.texture_tint,
            emission_color: self.style.emission_color,
            emissive: self.style.emissive,
            uv_strategy: self.style.uv_strategy,
            voxel_surface: None,
        }
    }

    pub fn render_projection_with_surface(
        &self,
        voxel_surface: ResolvedVoxelSurface,
    ) -> RenderMaterial {
        let mut material = self.render_projection();
        material.voxel_surface = Some(voxel_surface);
        material
    }
}
