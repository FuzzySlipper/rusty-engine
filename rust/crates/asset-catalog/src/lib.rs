//! The authored asset catalog: materials, textures and voxel atlases by asset
//! id, how one refers to another, and what stands in for one that is missing.
//! [`portable`] is the catalog a content pack carries.
//!
//! A catalog is trusted content. Resolving and projecting an entry report what
//! they cannot find; nothing here checks a catalog as a whole.

#![forbid(unsafe_code)]

mod catalog;
mod decode;
mod fallback;
mod material;
pub mod portable;

pub use catalog::{AssetCatalog, CatalogEntry, CatalogResolveError};
pub use decode::{decode_catalog, CatalogDecodeError};
pub use fallback::{fallback_for, AssetContext, FallbackOutcome, FallbackVisual};
pub use material::{
    AtlasInset, AtlasPadding, AtlasRegionDefinition, MaterialAuthority, MaterialDefinition,
    MaterialStyle, RenderMaterial, ResolvedVoxelSurface, ResolvedVoxelSurfaceMapping, Rgba,
    StructuralClass, TextureDefinition, TextureFilter, TextureWrap, UvStrategy, VoxelAlphaMode,
    VoxelAtlasDefinition, VoxelSurfaceBinding, VoxelSurfaceMapping, VoxelSurfaceResolutionError,
};
