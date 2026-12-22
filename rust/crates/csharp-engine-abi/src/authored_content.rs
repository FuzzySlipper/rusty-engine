//! Typed, retained authored-content catalog access for trusted NativeAOT products.

use crate::{
    NativeColor, NativeContentReferenceHandle, NativeOperationErrorReceipt, NativeUtf8Slice,
};
use std::ffi::c_void;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeAuthoredCatalogHandle {
    pub value: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAssetKind {
    Material = 0,
    StaticMesh = 1,
    AnimatedMesh = 2,
    Sprite = 3,
    SpriteSheet = 4,
    Texture = 5,
    AudioClip = 6,
    Font = 7,
    VoxelVolume = 8,
    VoxelObject = 9,
    Script = 10,
    Scene = 11,
}
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAssetVersionRequirementKind {
    Any = 0,
    Exact = 1,
    AtLeast = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAuthoredStructuralClass {
    Decorative = 0,
    Solid = 1,
    Structural = 2,
}
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAuthoredUvStrategy {
    Flat = 0,
    Planar = 1,
    Atlas = 2,
}
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAuthoredTextureFilter {
    /// Nearest texels at every distance, without mipmaps: crisp up close,
    /// aliasing where a texel is smaller than a pixel.
    Nearest = 0,
    /// Linear texels up close; mipmaps blended trilinearly and anisotropically
    /// at a distance.
    Linear = 1,
    /// Nearest texels up close; mipmaps blended trilinearly at a distance.
    /// Anisotropic filtering needs linear magnification, so surfaces at a
    /// grazing angle blur sooner than with `Linear`.
    NearestMipmapped = 2,
}
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAuthoredTextureWrap {
    Clamp = 0,
    Repeat = 1,
}
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAuthoredAtlasInset {
    HalfTexel = 0,
}
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAuthoredVoxelAlphaModeKind {
    Opaque = 0,
    Mask = 1,
    Blend = 2,
}
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAuthoredVoxelSurfaceMappingKind {
    Repeat = 0,
    Atlas = 1,
}
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAuthoredFallbackContext {
    DebugOverlay = 0,
    CosmeticSurface = 1,
    CollisionCritical = 2,
    BackgroundDecoration = 3,
}
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAuthoredFallbackOutcomeKind {
    UseFallback = 1,
    FailClosed = 2,
    Skip = 3,
}
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAuthoredFallbackVisual {
    None = 0,
    MagentaSquare = 1,
    GreyMaterial = 2,
}
/// Resolution outcomes that are ordinary read facts rather than transport failures. Invalid
/// references and required/hash-pinned misses remain strict operation errors.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAuthoredResolutionKind {
    Present = 1,
    Missing = 2,
    Stale = 3,
}

/// Typed stable identity. `id` carries its kind-prefixed canonical spelling.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredAssetReference {
    pub id: NativeUtf8Slice,
    pub version_kind: NativeAssetVersionRequirementKind,
    pub version: u32,
    pub has_hash: bool,
    /// Algorithm-agnostic lowercase even-length hex, never a Content SHA-256 word value.
    pub hash: NativeUtf8Slice,
}

/// Payload-free catalog entry. Material and the material/texture/voxel payload
/// families deliberately have no representation in this first authored-content tranche.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredCatalogEntryInput {
    pub id: NativeUtf8Slice,
    pub version: u32,
    pub has_hash: bool,
    pub hash: NativeUtf8Slice,
    pub has_source_path: bool,
    pub source_path: NativeUtf8Slice,
    pub has_label: bool,
    pub label: NativeUtf8Slice,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredCatalogDependencyInput {
    pub entry_id: NativeUtf8Slice,
    pub reference_id: NativeUtf8Slice,
    pub reference_version_kind: NativeAssetVersionRequirementKind,
    pub reference_version: u32,
    pub reference_has_hash: bool,
    pub reference_hash: NativeUtf8Slice,
}

/// One material payload attached to an entry in a grouped typed catalog admit.
/// Optional texture and voxel-surface values use their explicit `has_*` flags;
/// their accompanying fields must still be initialized by callers.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredMaterialInput {
    pub entry_id: NativeUtf8Slice,
    pub solid: bool,
    pub collidable: bool,
    pub occludes: bool,
    pub structural_class: NativeAuthoredStructuralClass,
    /// Linear RGBA.
    pub color: NativeColor,
    pub has_texture: bool,
    pub texture_id: NativeUtf8Slice,
    pub texture_version_kind: NativeAssetVersionRequirementKind,
    pub texture_version: u32,
    pub texture_has_hash: bool,
    pub texture_hash: NativeUtf8Slice,
    pub roughness: f32,
    /// Linear RGBA.
    pub texture_tint: NativeColor,
    /// Linear RGB; alpha unused.
    pub emission_color: NativeColor,
    pub emissive: f32,
    pub uv_strategy: NativeAuthoredUvStrategy,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredTextureInput {
    pub entry_id: NativeUtf8Slice,
    pub width: u32,
    pub height: u32,
    pub filter: NativeAuthoredTextureFilter,
    pub wrap: NativeAuthoredTextureWrap,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredVoxelAtlasInput {
    pub entry_id: NativeUtf8Slice,
    pub schema_version: u32,
    pub texture_id: NativeUtf8Slice,
    pub texture_version_kind: NativeAssetVersionRequirementKind,
    pub texture_version: u32,
    pub texture_has_hash: bool,
    pub texture_hash: NativeUtf8Slice,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredAtlasRegionInput {
    pub atlas_entry_id: NativeUtf8Slice,
    pub id: NativeUtf8Slice,
    pub content_min_x: u32,
    pub content_min_y: u32,
    pub content_extent_x: u32,
    pub content_extent_y: u32,
    pub padding_left: u16,
    pub padding_right: u16,
    pub padding_bottom: u16,
    pub padding_top: u16,
    pub inset: NativeAuthoredAtlasInset,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredVoxelSurfaceInput {
    pub material_entry_id: NativeUtf8Slice,
    pub schema_version: u32,
    pub mapping_kind: NativeAuthoredVoxelSurfaceMappingKind,
    pub texture_id: NativeUtf8Slice,
    pub texture_version_kind: NativeAssetVersionRequirementKind,
    pub texture_version: u32,
    pub texture_has_hash: bool,
    pub texture_hash: NativeUtf8Slice,
    pub atlas_id: NativeUtf8Slice,
    pub atlas_version_kind: NativeAssetVersionRequirementKind,
    pub atlas_version: u32,
    pub atlas_has_hash: bool,
    pub atlas_hash: NativeUtf8Slice,
    pub region: NativeUtf8Slice,
    pub tile_scale_x: f32,
    pub tile_scale_y: f32,
    pub tile_origin_x: f32,
    pub tile_origin_y: f32,
    pub alpha_mode: NativeAuthoredVoxelAlphaModeKind,
    pub alpha_cutoff: f32,
}
/// All catalog payload arrays remain borrowed only for the direct admit call.
/// Rust builds the catalog value and canonicalizes it before returning a handle.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredCatalogPayloadAdmitRequest {
    pub entries: *const NativeAuthoredCatalogEntryInput,
    pub entries_len: usize,
    pub dependencies: *const NativeAuthoredCatalogDependencyInput,
    pub dependencies_len: usize,
    pub materials: *const NativeAuthoredMaterialInput,
    pub materials_len: usize,
    pub textures: *const NativeAuthoredTextureInput,
    pub textures_len: usize,
    pub voxel_atlases: *const NativeAuthoredVoxelAtlasInput,
    pub voxel_atlases_len: usize,
    pub atlas_regions: *const NativeAuthoredAtlasRegionInput,
    pub atlas_regions_len: usize,
    pub voxel_surfaces: *const NativeAuthoredVoxelSurfaceInput,
    pub voxel_surfaces_len: usize,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredCatalogFromContentRequest {
    pub content: NativeContentReferenceHandle,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredCatalogResolveRequest {
    pub catalog: NativeAuthoredCatalogHandle,
    pub reference_id: NativeUtf8Slice,
    pub reference_version_kind: NativeAssetVersionRequirementKind,
    pub reference_version: u32,
    pub reference_has_hash: bool,
    pub reference_hash: NativeUtf8Slice,
    /// Required references reject absence or staleness rather than returning a fallback fact.
    pub required: bool,
    /// Applies only to optional Missing/Stale outcomes.
    pub fallback_context: NativeAuthoredFallbackContext,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredMaterialResolveRequest {
    pub catalog: NativeAuthoredCatalogHandle,
    pub material_id: NativeUtf8Slice,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredCatalogEntryReadout {
    pub id: NativeUtf8Slice,
    pub kind: NativeAssetKind,
    pub version: u32,
    pub has_hash: bool,
    pub hash: NativeUtf8Slice,
    pub has_source_path: bool,
    pub source_path: NativeUtf8Slice,
    pub has_label: bool,
    pub label: NativeUtf8Slice,
    pub dependency_count: u32,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredCatalogDependencyReadout {
    pub entry_id: NativeUtf8Slice,
    pub reference: NativeAuthoredAssetReference,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredMaterialReadout {
    pub entry_id: NativeUtf8Slice,
    pub solid: bool,
    pub collidable: bool,
    pub occludes: bool,
    pub structural_class: NativeAuthoredStructuralClass,
    /// Linear RGBA.
    pub color: NativeColor,
    pub has_texture: bool,
    pub texture: NativeAuthoredAssetReference,
    pub roughness: f32,
    /// Linear RGBA.
    pub texture_tint: NativeColor,
    /// Linear RGB; alpha unused.
    pub emission_color: NativeColor,
    pub emissive: f32,
    pub uv_strategy: NativeAuthoredUvStrategy,
    pub has_voxel_surface: bool,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredTextureReadout {
    pub entry_id: NativeUtf8Slice,
    pub width: u32,
    pub height: u32,
    pub filter: NativeAuthoredTextureFilter,
    pub wrap: NativeAuthoredTextureWrap,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredVoxelAtlasReadout {
    pub entry_id: NativeUtf8Slice,
    pub schema_version: u32,
    pub texture: NativeAuthoredAssetReference,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredAtlasRegionReadout {
    pub atlas_entry_id: NativeUtf8Slice,
    pub id: NativeUtf8Slice,
    pub content_min_x: u32,
    pub content_min_y: u32,
    pub content_extent_x: u32,
    pub content_extent_y: u32,
    pub padding_left: u16,
    pub padding_right: u16,
    pub padding_bottom: u16,
    pub padding_top: u16,
    pub inset: NativeAuthoredAtlasInset,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredVoxelSurfaceReadout {
    pub material_entry_id: NativeUtf8Slice,
    pub schema_version: u32,
    pub mapping_kind: NativeAuthoredVoxelSurfaceMappingKind,
    pub texture: NativeAuthoredAssetReference,
    pub atlas: NativeAuthoredAssetReference,
    pub region: NativeUtf8Slice,
    pub tile_scale_x: f32,
    pub tile_scale_y: f32,
    pub tile_origin_x: f32,
    pub tile_origin_y: f32,
    pub alpha_mode: NativeAuthoredVoxelAlphaModeKind,
    pub alpha_cutoff: f32,
    /// False for catalog inspection. True only for the named owner resolution
    /// operations, which fill actual entry versions and texture sampling facts.
    pub has_resolved_mapping: bool,
    pub resolved_texture_version: u32,
    pub resolved_atlas_version: u32,
    pub resolved_filter: NativeAuthoredTextureFilter,
    pub resolved_wrap: NativeAuthoredTextureWrap,
    /// The exact texture reference selected by the owner, including the atlas
    /// texture for atlas mappings. Empty unless `has_resolved_mapping` is true.
    pub resolved_texture: NativeAuthoredAssetReference,
    pub has_resolved_region: bool,
    pub resolved_region_id: NativeUtf8Slice,
    pub resolved_region_min_x: u32,
    pub resolved_region_min_y: u32,
    pub resolved_region_extent_x: u32,
    pub resolved_region_extent_y: u32,
    pub resolved_region_padding_left: u16,
    pub resolved_region_padding_right: u16,
    pub resolved_region_padding_bottom: u16,
    pub resolved_region_padding_top: u16,
    pub resolved_region_inset: NativeAuthoredAtlasInset,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredCatalogReadoutResult {
    pub entry_count: u32,
    pub entries: *const NativeAuthoredCatalogEntryReadout,
    pub entries_len: usize,
    pub dependencies: *const NativeAuthoredCatalogDependencyReadout,
    pub dependencies_len: usize,
    pub materials: *const NativeAuthoredMaterialReadout,
    pub materials_len: usize,
    pub textures: *const NativeAuthoredTextureReadout,
    pub textures_len: usize,
    pub voxel_atlases: *const NativeAuthoredVoxelAtlasReadout,
    pub voxel_atlases_len: usize,
    pub atlas_regions: *const NativeAuthoredAtlasRegionReadout,
    pub atlas_regions_len: usize,
    pub voxel_surfaces: *const NativeAuthoredVoxelSurfaceReadout,
    pub voxel_surfaces_len: usize,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredResolvedEntryResult {
    pub entry: *const NativeAuthoredCatalogEntryReadout,
    pub entry_len: usize,
    pub dependencies: *const NativeAuthoredCatalogDependencyReadout,
    pub dependencies_len: usize,
    pub materials: *const NativeAuthoredMaterialReadout,
    pub materials_len: usize,
    pub textures: *const NativeAuthoredTextureReadout,
    pub textures_len: usize,
    pub voxel_atlases: *const NativeAuthoredVoxelAtlasReadout,
    pub voxel_atlases_len: usize,
    pub atlas_regions: *const NativeAuthoredAtlasRegionReadout,
    pub atlas_regions_len: usize,
    pub voxel_surfaces: *const NativeAuthoredVoxelSurfaceReadout,
    pub voxel_surfaces_len: usize,
    pub outcome: NativeAuthoredResolutionKind,
    pub has_fallback: bool,
    pub fallback: NativeAuthoredFallbackReadout,
}
/// Owner-derived render and collision material facts. This contains no renderer
/// resources or realization handles; C# remains a consumer of the projection.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredMaterialResolutionResult {
    pub materials: *const NativeAuthoredMaterialReadout,
    pub materials_len: usize,
    pub voxel_surfaces: *const NativeAuthoredVoxelSurfaceReadout,
    pub voxel_surfaces_len: usize,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAuthoredFallbackReadout {
    pub outcome: NativeAuthoredFallbackOutcomeKind,
    pub visual: NativeAuthoredFallbackVisual,
    pub reason: NativeUtf8Slice,
}
pub type NativeAdmitAuthoredCatalogFromContent = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAuthoredCatalogFromContentRequest,
    *mut NativeAuthoredCatalogHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeAdmitAuthoredCatalogPayload = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAuthoredCatalogPayloadAdmitRequest,
    *mut NativeAuthoredCatalogHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyAuthoredCatalog = unsafe extern "C" fn(
    *mut c_void,
    NativeAuthoredCatalogHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadAuthoredCatalog = unsafe extern "C" fn(
    *mut c_void,
    NativeAuthoredCatalogHandle,
    *mut NativeAuthoredCatalogReadoutResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeResolveAuthoredCatalogReference = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAuthoredCatalogResolveRequest,
    *mut NativeAuthoredResolvedEntryResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeResolveAuthoredMaterial = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAuthoredMaterialResolveRequest,
    *mut NativeAuthoredMaterialResolutionResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
