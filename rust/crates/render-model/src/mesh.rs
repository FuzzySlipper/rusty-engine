use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{validate_asset_id, RenderAssetError, RenderAssetKind, RenderMetadata, Transform};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MeshAttributeKind {
    F32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MeshAttributeName {
    Position,
    Normal,
    Uv,
    Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeshAttribute {
    pub name: MeshAttributeName,
    pub components: u8,
    pub kind: MeshAttributeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MeshIndexWidth {
    U32,
}

/// Stable byte layout used by content-addressed mesh resources. The matching
/// resource header and stream order are defined by `mesh_resource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MeshResourceEncoding {
    PackedStreamsLeV1,
    PackedStreamsLeV2,
    PackedStreamsLeV3,
}

/// Prefix of the retained materials a payload mesh's groups bind by slot:
/// slot `N` draws `voxel-material/N`.
pub const PAYLOAD_SLOT_MATERIAL_PREFIX: &str = "voxel-material/";

/// Largest integer-valued tile coordinate that survives an f32 transport
/// exactly. Voxel producers use the same limit when admitting coordinates.
pub const MAX_EXACT_VOXEL_TILE_COORDINATE: f32 = 16_777_216.0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeshBufferLayout {
    pub vertex_count: u32,
    pub index_count: u32,
    pub index_width: MeshIndexWidth,
    pub attributes: Vec<MeshAttribute>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeshGroupDescriptor {
    pub material_slot: u16,
    pub start: u32,
    pub count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeshBoundsDescriptor {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl MeshBoundsDescriptor {
    pub fn validate(self) -> Result<(), MeshDescriptorError> {
        if !self
            .min
            .iter()
            .chain(self.max.iter())
            .all(|value| value.is_finite())
        {
            return Err(MeshDescriptorError::InvalidBounds);
        }
        if (0..3).any(|axis| self.max[axis] < self.min[axis]) {
            return Err(MeshDescriptorError::InvalidBounds);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MeshProvenance {
    VoxelChunk,
    VoxelObject,
    StaticAsset,
    #[default]
    Generated,
    Debug,
}

/// One stream of an inline mesh payload, shared rather than copied: a
/// payload built from retained streams (a voxel chunk's mesh), cloned, or
/// read by the renderer copies no values. It serializes as its values.
#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MeshStream<T>(std::sync::Arc<Vec<T>>);

impl<T> MeshStream<T> {
    /// The values, to change in place; copied first if another holder shares them.
    pub fn make_mut(&mut self) -> &mut Vec<T>
    where
        T: Clone,
    {
        std::sync::Arc::make_mut(&mut self.0)
    }

    /// The values, copied only if another holder shares them.
    pub fn into_vec(self) -> Vec<T>
    where
        T: Clone,
    {
        std::sync::Arc::try_unwrap(self.0).unwrap_or_else(|shared| (*shared).clone())
    }
}

impl<T> std::ops::Deref for MeshStream<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.0
    }
}

/// Changing the values copies them first if another holder shares them.
impl<T: Clone> std::ops::DerefMut for MeshStream<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        std::sync::Arc::make_mut(&mut self.0).as_mut_slice()
    }
}

impl<'a, T> IntoIterator for &'a MeshStream<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<T> From<Vec<T>> for MeshStream<T> {
    fn from(values: Vec<T>) -> Self {
        Self(std::sync::Arc::new(values))
    }
}

impl<T: PartialEq> PartialEq<[T]> for MeshStream<T> {
    fn eq(&self, other: &[T]) -> bool {
        self.0.as_slice() == other
    }
}

impl<T: PartialEq, const N: usize> PartialEq<[T; N]> for MeshStream<T> {
    fn eq(&self, other: &[T; N]) -> bool {
        self.0.as_slice() == other
    }
}

impl<T: PartialEq> PartialEq<Vec<T>> for MeshStream<T> {
    fn eq(&self, other: &Vec<T>) -> bool {
        *self.0 == *other
    }
}

impl<T> FromIterator<T> for MeshStream<T> {
    fn from_iter<I: IntoIterator<Item = T>>(values: I) -> Self {
        Self(std::sync::Arc::new(values.into_iter().collect()))
    }
}

impl<T> From<std::sync::Arc<Vec<T>>> for MeshStream<T> {
    fn from(values: std::sync::Arc<Vec<T>>) -> Self {
        Self(values)
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for MeshStream<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MeshPayloadSource {
    Inline {
        positions: MeshStream<f32>,
        normals: MeshStream<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uvs: Option<MeshStream<f32>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        colors: Option<MeshStream<f32>>,
        indices: MeshStream<u32>,
    },
    /// Durable, content-addressed bytes resolved by an explicit renderer host.
    /// The identity names bytes, not a filesystem path or network location.
    Resource {
        resource: String,
        content_hash: String,
        byte_length: u32,
        encoding: MeshResourceEncoding,
        positions_byte_offset: u32,
        normals_byte_offset: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uvs_byte_offset: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        colors_byte_offset: Option<u32>,
        indices_byte_offset: u32,
    },
}

/// How many terrain layer weights a mesh carries per vertex
/// ([`MeshPayloadDescriptor::layer_weights`]): its palette's size.
pub const LAYER_WEIGHTS_PER_VERTEX: usize = 16;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeshPayloadDescriptor {
    pub layout: MeshBufferLayout,
    pub groups: Vec<MeshGroupDescriptor>,
    pub bounds: MeshBoundsDescriptor,
    pub source: MeshPayloadSource,
    pub provenance: MeshProvenance,
    /// Terrain layer weights, [`LAYER_WEIGHTS_PER_VERTEX`] unorm8 per vertex
    /// in [`Self::layer_palette`]'s order (a voxel chunk or heightfield tile
    /// meshed with terrain layers, or a product mesh's own). The shader
    /// draws the four heaviest at each pixel; the vertex colours stay a
    /// tint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_weights: Option<MeshStream<u8>>,
    /// The layer of a terrain layer material each weight stands for, up to
    /// [`LAYER_WEIGHTS_PER_VERTEX`] of them, each below
    /// [`crate::MAX_TERRAIN_LAYERS`] (`svc_mesh::MeshPayload::layer_palette`,
    /// or a product mesh's own). Empty: the weights are layers 0 to 15.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layer_palette: Vec<u8>,
    /// A scattered copy of this mesh stands upright and turns about the
    /// vertical to face the camera: its positions are a quad, x across and y
    /// up from the copy's origin. Its material's `billboard` shades it. It
    /// casts no shadow, and ray-traced passes do not see it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub billboard: bool,
    /// The vertex colours' alpha is ambient occlusion (a voxel chunk meshed
    /// with vertex occlusion), scaling the ambient, hemisphere and sky light.
    #[serde(default, skip_serializing_if = "is_false")]
    pub vertex_occlusion: bool,
    /// Where triplanar materials project this mesh's positions from. Without
    /// it they project its object-space positions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture_space: Option<MeshTextureSpace>,
    /// A coarse signed distance field over a box of the mesh's own space,
    /// for distance-field ambient occlusion. Voxel chunks carry one
    /// (`svc_mesh::distance_field`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance_field: Option<MeshDistanceField>,
    /// Where each vertex morphs to with distance from its parent node's
    /// focus (`RenderDiff::SetMorphFocus`): a heightfield tile's coarser
    /// surface beneath it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub morph: Option<MeshMorph>,
    /// Four values per vertex that the Engine never reads, for a product
    /// shader's shade stage (`Surface.product_data`, render-wgpu
    /// `PRODUCT_DATA`): an inline product mesh's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_data: Option<MeshStream<f32>>,
    /// Two values per vertex: a heightfield's water's bed depth (the water
    /// over the drawn ground) and its change by the morph's end
    /// (render-wgpu `WATER_BED`). The water is cut where it reaches 0, and
    /// its look reads its depth from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water_bed: Option<MeshStream<f32>>,
}

/// A geomorph (a heightfield tile's, render-wgpu `MORPH`): each vertex's
/// target as three floats, its height change (along the mesh's y) and its
/// target normal's x and z (the normal's y is the positive remainder). A
/// vertex is drawn whole at a horizontal (x, z) Chebyshev distance of
/// `start` or less from the parent's focus, in the mesh's own units, at its
/// target from `end` on, and between them by the linear share. Without a
/// focus it is drawn whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeshMorph {
    pub targets: Vec<f32>,
    pub start: f32,
    pub end: f32,
}

impl MeshMorph {
    fn validate(&self, vertex_count: u32) -> Result<(), MeshDescriptorError> {
        let expected = vertex_count as usize * 3;
        if self.targets.len() != expected {
            return Err(MeshDescriptorError::MorphLengthMismatch {
                expected,
                actual: self.targets.len(),
            });
        }
        if !(self.targets.iter().all(|value| value.is_finite())
            && self.start.is_finite()
            && self.end.is_finite())
            || self.start < 0.0
            || self.end <= self.start
        {
            return Err(MeshDescriptorError::InvalidMorph);
        }
        Ok(())
    }
}

/// A mesh's signed distance field: `cells`³ bytes, x fastest, over the box
/// from `origin` spanning `extent` in the mesh's own space. A byte encodes
/// `(distance / reach + 1) / 2` with distances in cells and the reach the
/// renderer and mesher agree on (`svc_mesh::distance_field::REACH`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeshDistanceField {
    pub cells: u32,
    pub origin: [f32; 3],
    pub extent: [f32; 3],
    pub data: Vec<u8>,
}

impl MeshDistanceField {
    pub fn validate(&self) -> Result<(), MeshDescriptorError> {
        let expected = (self.cells as usize).pow(3);
        if self.data.len() != expected {
            return Err(MeshDescriptorError::DistanceFieldLengthMismatch {
                expected,
                actual: self.data.len(),
            });
        }
        if !self
            .origin
            .iter()
            .chain(&self.extent)
            .all(|value| value.is_finite())
            || self.extent.iter().any(|value| *value <= 0.0)
        {
            return Err(MeshDescriptorError::InvalidDistanceFieldBox);
        }
        Ok(())
    }
}

/// A mesh's texture space: `position / cell_size + origin`, in voxel cells,
/// the space a voxel mesh's tile coordinates are in. Voxel chunks carry it
/// so triplanar planes line up with cube faces across chunks and world-origin
/// rebases.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeshTextureSpace {
    pub cell_size: f32,
    pub origin: [f32; 3],
    /// The mesh's uvs are its texture space's x and z (a heightfield tile's):
    /// the renderer draws them from each vertex's texture-space position,
    /// whose origin it keeps small far from the world origin, in place of
    /// the uv stream's absolute values.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plane_uvs: bool,
}

impl MeshPayloadDescriptor {
    pub fn validate(&self) -> Result<(), MeshDescriptorError> {
        self.bounds.validate()?;
        validate_attributes(&self.layout)?;
        if let Some(field) = &self.distance_field {
            field.validate()?;
        }
        if let Some(morph) = &self.morph {
            morph.validate(self.layout.vertex_count)?;
        }
        if let Some(weights) = &self.layer_weights {
            let expected = self.layout.vertex_count as usize * LAYER_WEIGHTS_PER_VERTEX;
            if weights.len() != expected {
                return Err(MeshDescriptorError::LayerWeightsLengthMismatch {
                    expected,
                    actual: weights.len(),
                });
            }
        }
        if self.layer_palette.len() > LAYER_WEIGHTS_PER_VERTEX
            || self
                .layer_palette
                .iter()
                .any(|layer| usize::from(*layer) >= crate::MAX_TERRAIN_LAYERS)
        {
            return Err(MeshDescriptorError::InvalidLayerPalette);
        }
        if let Some(data) = &self.product_data {
            let expected = self.layout.vertex_count as usize * 4;
            if data.len() != expected {
                return Err(MeshDescriptorError::ProductDataLengthMismatch {
                    expected,
                    actual: data.len(),
                });
            }
        }
        if let Some(bed) = &self.water_bed {
            let expected = self.layout.vertex_count as usize * 2;
            if bed.len() != expected {
                return Err(MeshDescriptorError::WaterBedLengthMismatch {
                    expected,
                    actual: bed.len(),
                });
            }
        }
        match &self.source {
            MeshPayloadSource::Inline {
                positions,
                normals,
                uvs,
                colors,
                indices,
            } => {
                if !positions
                    .iter()
                    .chain(normals)
                    .chain(uvs.iter().flatten())
                    .chain(colors.iter().flatten())
                    .all(|value| value.is_finite())
                {
                    return Err(MeshDescriptorError::NonFiniteAttribute);
                }
                let expected = self.layout.vertex_count as usize * 3;
                if positions.len() != expected {
                    return Err(MeshDescriptorError::AttributeLengthMismatch {
                        name: MeshAttributeName::Position,
                        expected,
                        actual: positions.len(),
                    });
                }
                if normals.len() != expected {
                    return Err(MeshDescriptorError::AttributeLengthMismatch {
                        name: MeshAttributeName::Normal,
                        expected,
                        actual: normals.len(),
                    });
                }
                validate_optional_uv_stream(&self.layout, uvs.as_deref())?;
                validate_optional_color_stream(&self.layout, colors.as_deref())?;
                if matches!(
                    self.provenance,
                    MeshProvenance::VoxelChunk | MeshProvenance::VoxelObject
                ) && uvs.as_ref().is_some_and(|values| {
                    values
                        .iter()
                        .any(|value| value.abs() > MAX_EXACT_VOXEL_TILE_COORDINATE)
                }) {
                    return Err(MeshDescriptorError::VoxelTileCoordinateOutOfRange);
                }
                if indices.len() != self.layout.index_count as usize {
                    return Err(MeshDescriptorError::IndexLengthMismatch {
                        expected: self.layout.index_count as usize,
                        actual: indices.len(),
                    });
                }
                if let Some(index) = indices
                    .iter()
                    .copied()
                    .find(|index| *index >= self.layout.vertex_count)
                {
                    return Err(MeshDescriptorError::IndexOutOfRange {
                        index,
                        vertex_count: self.layout.vertex_count,
                    });
                }
            }
            MeshPayloadSource::Resource {
                resource,
                content_hash,
                byte_length,
                encoding,
                positions_byte_offset,
                normals_byte_offset,
                uvs_byte_offset,
                colors_byte_offset,
                indices_byte_offset,
                ..
            } => validate_resource_source(
                &self.layout,
                resource,
                content_hash,
                *byte_length,
                ResourceStreamSource {
                    encoding: *encoding,
                    positions_byte_offset: *positions_byte_offset,
                    normals_byte_offset: *normals_byte_offset,
                    uvs_byte_offset: *uvs_byte_offset,
                    colors_byte_offset: *colors_byte_offset,
                    indices_byte_offset: *indices_byte_offset,
                },
            )?,
        }

        let mut cursor = 0_u32;
        for group in &self.groups {
            if group.start != cursor {
                return Err(MeshDescriptorError::GroupsDoNotTile {
                    expected_start: cursor,
                    actual_start: group.start,
                });
            }
            cursor =
                cursor
                    .checked_add(group.count)
                    .ok_or(MeshDescriptorError::GroupOutOfRange {
                        start: group.start,
                        count: group.count,
                        index_count: self.layout.index_count,
                    })?;
            if cursor > self.layout.index_count {
                return Err(MeshDescriptorError::GroupOutOfRange {
                    start: group.start,
                    count: group.count,
                    index_count: self.layout.index_count,
                });
            }
        }
        if cursor != self.layout.index_count {
            return Err(MeshDescriptorError::GroupsDoNotCover {
                covered: cursor,
                index_count: self.layout.index_count,
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
struct ResourceStreamSource {
    encoding: MeshResourceEncoding,
    positions_byte_offset: u32,
    normals_byte_offset: u32,
    uvs_byte_offset: Option<u32>,
    colors_byte_offset: Option<u32>,
    indices_byte_offset: u32,
}

fn validate_resource_source(
    layout: &MeshBufferLayout,
    resource: &str,
    content_hash: &str,
    byte_length: u32,
    streams: ResourceStreamSource,
) -> Result<(), MeshDescriptorError> {
    let ResourceStreamSource {
        encoding,
        positions_byte_offset,
        normals_byte_offset,
        uvs_byte_offset,
        colors_byte_offset,
        indices_byte_offset,
    } = streams;
    crate::validate_mesh_resource_identity(resource, content_hash)
        .map_err(|_| MeshDescriptorError::InvalidResourceIdentity)?;
    if !(crate::MESH_RESOURCE_HEADER_BYTES..=crate::MAX_MESH_RESOURCE_BYTES).contains(&byte_length)
    {
        return Err(MeshDescriptorError::InvalidResourceByteLength { byte_length });
    }
    validate_optional_uv_offset(layout, uvs_byte_offset)?;
    validate_optional_color_offset(layout, colors_byte_offset)?;
    if matches!(encoding, MeshResourceEncoding::PackedStreamsLeV1)
        && (uvs_byte_offset.is_some() || colors_byte_offset.is_some())
    {
        return Err(MeshDescriptorError::ResourceEncodingDoesNotMatchAttributes);
    }
    if matches!(encoding, MeshResourceEncoding::PackedStreamsLeV2)
        && (uvs_byte_offset.is_none() || colors_byte_offset.is_some())
    {
        return Err(MeshDescriptorError::ResourceEncodingDoesNotMatchAttributes);
    }
    if matches!(encoding, MeshResourceEncoding::PackedStreamsLeV3) && colors_byte_offset.is_none() {
        return Err(MeshDescriptorError::ResourceEncodingDoesNotMatchAttributes);
    }
    for offset in [
        positions_byte_offset,
        normals_byte_offset,
        indices_byte_offset,
    ]
    .into_iter()
    .chain(uvs_byte_offset)
    .chain(colors_byte_offset)
    {
        if offset < crate::MESH_RESOURCE_HEADER_BYTES || offset % 4 != 0 {
            return Err(MeshDescriptorError::InvalidResourceOffset { offset });
        }
    }

    let positions_bytes = u64::from(layout.vertex_count) * 3 * 4;
    let normals_bytes = positions_bytes;
    let uvs_bytes = u64::from(layout.vertex_count) * 2 * 4;
    let colors_bytes = u64::from(layout.vertex_count) * 4 * 4;
    let indices_bytes = u64::from(layout.index_count) * 4;
    let positions_end = u64::from(positions_byte_offset) + positions_bytes;
    let normals_end = u64::from(normals_byte_offset) + normals_bytes;
    let uvs_end = uvs_byte_offset.map(|offset| u64::from(offset) + uvs_bytes);
    let colors_end = colors_byte_offset.map(|offset| u64::from(offset) + colors_bytes);
    let indices_end = u64::from(indices_byte_offset) + indices_bytes;
    if positions_end > u64::from(byte_length)
        || normals_end > u64::from(byte_length)
        || uvs_end.is_some_and(|end| end > u64::from(byte_length))
        || colors_end.is_some_and(|end| end > u64::from(byte_length))
        || indices_end > u64::from(byte_length)
    {
        return Err(MeshDescriptorError::ResourceStreamOutOfRange { byte_length });
    }
    if positions_end > u64::from(normals_byte_offset)
        || uvs_byte_offset.is_some_and(|offset| normals_end > u64::from(offset))
        || colors_byte_offset
            .is_some_and(|offset| uvs_end.unwrap_or(normals_end) > u64::from(offset))
        || colors_end.or(uvs_end).unwrap_or(normals_end) > u64::from(indices_byte_offset)
    {
        return Err(MeshDescriptorError::ResourceStreamsOverlap);
    }
    Ok(())
}

fn validate_optional_uv_stream(
    layout: &MeshBufferLayout,
    uvs: Option<&[f32]>,
) -> Result<(), MeshDescriptorError> {
    let declared = layout
        .attributes
        .iter()
        .any(|attribute| attribute.name == MeshAttributeName::Uv);
    if declared != uvs.is_some() {
        return Err(MeshDescriptorError::OptionalAttributeSourceMismatch {
            name: MeshAttributeName::Uv,
        });
    }
    if let Some(values) = uvs {
        let expected = layout.vertex_count as usize * 2;
        if values.len() != expected {
            return Err(MeshDescriptorError::AttributeLengthMismatch {
                name: MeshAttributeName::Uv,
                expected,
                actual: values.len(),
            });
        }
    }
    Ok(())
}

fn validate_optional_uv_offset(
    layout: &MeshBufferLayout,
    offset: Option<u32>,
) -> Result<(), MeshDescriptorError> {
    let declared = layout
        .attributes
        .iter()
        .any(|attribute| attribute.name == MeshAttributeName::Uv);
    if declared != offset.is_some() {
        return Err(MeshDescriptorError::OptionalAttributeSourceMismatch {
            name: MeshAttributeName::Uv,
        });
    }
    Ok(())
}

fn validate_optional_color_stream(
    layout: &MeshBufferLayout,
    colors: Option<&[f32]>,
) -> Result<(), MeshDescriptorError> {
    let declared = layout
        .attributes
        .iter()
        .any(|attribute| attribute.name == MeshAttributeName::Color);
    if declared != colors.is_some() {
        return Err(MeshDescriptorError::OptionalAttributeSourceMismatch {
            name: MeshAttributeName::Color,
        });
    }
    if let Some(values) = colors {
        let expected = layout.vertex_count as usize * 4;
        if values.len() != expected {
            return Err(MeshDescriptorError::AttributeLengthMismatch {
                name: MeshAttributeName::Color,
                expected,
                actual: values.len(),
            });
        }
        // Colour channels have no upper bound; alpha stays a share, as
        // blending takes `1 - alpha`.
        if values
            .as_chunks::<4>()
            .0
            .iter()
            .any(|color| !valid_vertex_color(color))
        {
            return Err(MeshDescriptorError::ColorOutOfRange);
        }
    }
    Ok(())
}

fn valid_vertex_color(color: &[f32; 4]) -> bool {
    color[..3].iter().all(|channel| *channel >= 0.0) && (0.0..=1.0).contains(&color[3])
}

fn validate_optional_color_offset(
    layout: &MeshBufferLayout,
    offset: Option<u32>,
) -> Result<(), MeshDescriptorError> {
    let declared = layout
        .attributes
        .iter()
        .any(|attribute| attribute.name == MeshAttributeName::Color);
    if declared != offset.is_some() {
        return Err(MeshDescriptorError::OptionalAttributeSourceMismatch {
            name: MeshAttributeName::Color,
        });
    }
    Ok(())
}

fn validate_attributes(layout: &MeshBufferLayout) -> Result<(), MeshDescriptorError> {
    let mut names = BTreeSet::new();
    for attribute in &layout.attributes {
        if !names.insert(attribute.name as u8) {
            return Err(MeshDescriptorError::DuplicateAttribute {
                name: attribute.name,
            });
        }
        let expected = match attribute.name {
            MeshAttributeName::Position | MeshAttributeName::Normal => 3,
            MeshAttributeName::Uv => 2,
            MeshAttributeName::Color => 4,
        };
        if attribute.components != expected {
            return Err(MeshDescriptorError::InvalidAttributeComponents {
                name: attribute.name,
                expected,
                actual: attribute.components,
            });
        }
    }
    for required in [MeshAttributeName::Position, MeshAttributeName::Normal] {
        if !layout.attributes.iter().any(|value| value.name == required) {
            return Err(MeshDescriptorError::MissingAttribute { name: required });
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeshDescriptorError {
    MissingAttribute {
        name: MeshAttributeName,
    },
    DuplicateAttribute {
        name: MeshAttributeName,
    },
    InvalidAttributeComponents {
        name: MeshAttributeName,
        expected: u8,
        actual: u8,
    },
    AttributeLengthMismatch {
        name: MeshAttributeName,
        expected: usize,
        actual: usize,
    },
    IndexLengthMismatch {
        expected: usize,
        actual: usize,
    },
    IndexOutOfRange {
        index: u32,
        vertex_count: u32,
    },
    GroupsDoNotTile {
        expected_start: u32,
        actual_start: u32,
    },
    GroupsDoNotCover {
        covered: u32,
        index_count: u32,
    },
    GroupOutOfRange {
        start: u32,
        count: u32,
        index_count: u32,
    },
    InvalidBounds,
    NonFiniteAttribute,
    DistanceFieldLengthMismatch {
        expected: usize,
        actual: usize,
    },
    InvalidDistanceFieldBox,
    MorphLengthMismatch {
        expected: usize,
        actual: usize,
    },
    InvalidMorph,
    LayerWeightsLengthMismatch {
        expected: usize,
        actual: usize,
    },
    /// More layers than [`LAYER_WEIGHTS_PER_VERTEX`], or a layer from
    /// [`crate::MAX_TERRAIN_LAYERS`] on.
    InvalidLayerPalette,
    ProductDataLengthMismatch {
        expected: usize,
        actual: usize,
    },
    WaterBedLengthMismatch {
        expected: usize,
        actual: usize,
    },
    OptionalAttributeSourceMismatch {
        name: MeshAttributeName,
    },
    ColorOutOfRange,
    VoxelTileCoordinateOutOfRange,
    InvalidResourceIdentity,
    InvalidResourceByteLength {
        byte_length: u32,
    },
    InvalidResourceOffset {
        offset: u32,
    },
    ResourceStreamOutOfRange {
        byte_length: u32,
    },
    ResourceStreamsOverlap,
    ResourceEncodingDoesNotMatchAttributes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeshMaterialSlot {
    pub slot: u16,
    pub material: String,
}

impl MeshMaterialSlot {
    fn validate(&self) -> Result<(), RenderAssetError> {
        validate_asset_id(&self.material, RenderAssetKind::Material)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MeshCollisionPolicy {
    #[default]
    VisualOnly,
    Proxy {
        proxy_asset: String,
    },
    AabbFallback,
    /// Use the exact validated mesh positions and triangle indices. The caller
    /// resolves any content-addressed payload bytes before constructing the
    /// host-neutral collision projection.
    Trimesh,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StaticMeshAsset {
    pub asset: String,
    pub payload: MeshPayloadDescriptor,
    pub material_slots: Vec<MeshMaterialSlot>,
    pub collision: MeshCollisionPolicy,
    /// Read and uploaded off the thread that defines it: what draws it
    /// draws once it is ready (`render_wgpu`'s deferred preparation).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
}

impl StaticMeshAsset {
    pub fn validate(&self) -> Result<(), StaticMeshError> {
        validate_asset_id(&self.asset, RenderAssetKind::StaticMesh)
            .map_err(StaticMeshError::Asset)?;
        self.payload.validate().map_err(StaticMeshError::Payload)?;
        validate_slots(&self.material_slots).map_err(StaticMeshError::MaterialSlot)?;
        for group in &self.payload.groups {
            if !self
                .material_slots
                .iter()
                .any(|slot| slot.slot == group.material_slot)
            {
                return Err(StaticMeshError::GroupSlotUnbound {
                    slot: group.material_slot,
                });
            }
        }
        if let MeshCollisionPolicy::Proxy { proxy_asset } = &self.collision {
            validate_asset_id(proxy_asset, RenderAssetKind::StaticMesh)
                .map_err(StaticMeshError::CollisionProxy)?;
        }
        Ok(())
    }

    pub fn resolve_collision(&self) -> CollisionResolution {
        match &self.collision {
            MeshCollisionPolicy::VisualOnly => CollisionResolution::None,
            MeshCollisionPolicy::Proxy { proxy_asset } => CollisionResolution::Proxy {
                proxy_asset: proxy_asset.clone(),
            },
            MeshCollisionPolicy::AabbFallback => CollisionResolution::Aabb {
                min: self.payload.bounds.min,
                max: self.payload.bounds.max,
            },
            MeshCollisionPolicy::Trimesh => CollisionResolution::Trimesh {
                payload: Box::new(self.payload.clone()),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CollisionResolution {
    None,
    Proxy { proxy_asset: String },
    Aabb { min: [f32; 3], max: [f32; 3] },
    Trimesh { payload: Box<MeshPayloadDescriptor> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaticMeshError {
    Asset(RenderAssetError),
    Payload(MeshDescriptorError),
    MaterialSlot(MeshMaterialSlotError),
    GroupSlotUnbound { slot: u16 },
    CollisionProxy(RenderAssetError),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StaticMeshInstanceDescriptor {
    pub asset: String,
    pub transform: Transform,
    pub visible: bool,
    pub material_overrides: Vec<MeshMaterialSlot>,
    pub metadata: RenderMetadata,
    /// The layer a root instance draws in; children take their root's.
    #[serde(default, skip_serializing_if = "crate::RenderLayer::is_scene")]
    pub layer: crate::RenderLayer,
    /// Whether the instance's parts cast shadows (`Cast` by default).
    #[serde(default, skip_serializing_if = "crate::ShadowCasting::is_cast")]
    pub shadow_casting: crate::ShadowCasting,
}

impl StaticMeshInstanceDescriptor {
    pub fn validate(&self) -> Result<(), StaticMeshInstanceError> {
        validate_asset_id(&self.asset, RenderAssetKind::StaticMesh)
            .map_err(StaticMeshInstanceError::Asset)?;
        validate_slots(&self.material_overrides).map_err(StaticMeshInstanceError::MaterialSlot)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaticMeshInstanceError {
    Asset(RenderAssetError),
    MaterialSlot(MeshMaterialSlotError),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnimatedMeshRuntimeFormat {
    #[default]
    Glb,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnimationLoopMode {
    Once,
    #[default]
    Repeat,
    PingPong,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimationClipDescriptor {
    pub id: String,
    pub name: Option<String>,
    pub duration_seconds: Option<f32>,
}

/// A semantic signature for direct clip playback against a particular rig.
///
/// This is deliberately a declared, hash-addressable fact rather than a loose
/// "humanoid" label. `asset-import` derives and validates it once at admission
/// and decides clip-pack compatibility with it; the asset validators and
/// renderer backends bind by its joint identities (skin joint node names) and
/// do not re-validate it (see `docs/architecture.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimationRigSignature {
    pub joints: Vec<AnimationRigJoint>,
    pub bind_rest_hash: String,
    pub bind_rest_convention: AnimationBindRestConvention,
    pub root_convention: AnimationRootConvention,
    pub root_joint_id: String,
    /// Every top-level joint in this exact imported forest, in code-unit
    /// order.  This is retained as a fact instead of asking a renderer to
    /// rediscover the forest from an arbitrary object hierarchy.
    pub structural_root_ids: Vec<String>,
    /// Roots whose translation the owner has explicitly designated as motion
    /// rather than authored pose.  Importers leave this empty when source
    /// channels do not carry that semantic distinction.
    pub designated_motion_root_ids: Vec<String>,
    /// Joint identities which carry authored translation channels that are
    /// presentation pose.  This includes structural roots when no motion
    /// root can be selected without guessing.
    pub authored_pose_translation_joint_ids: Vec<String>,
}

impl AnimationRigSignature {
    /// Validates the Engine's declared skeleton surface. A rig may contain a
    /// deterministic forest.  Structural roots, designated motion roots, and
    /// authored pose translations are separate typed facts: no root-motion
    /// meaning is inferred from a joint's name or from merely being a root.
    pub fn validate(&self) -> Result<(), AnimationRigSignatureError> {
        if self.joints.is_empty() || !valid_sha256(&self.bind_rest_hash) {
            return Err(AnimationRigSignatureError::Invalid);
        }
        let mut joints = BTreeSet::new();
        for joint in &self.joints {
            if !valid_joint_id(&joint.id) || !joints.insert(joint.id.as_str()) {
                return Err(AnimationRigSignatureError::Invalid);
            }
        }
        for joint in &self.joints {
            if joint
                .parent
                .as_ref()
                .is_some_and(|parent| parent == &joint.id || !joints.contains(parent.as_str()))
            {
                return Err(AnimationRigSignatureError::Invalid);
            }
        }
        let mut actual_structural_roots = self
            .joints
            .iter()
            .filter(|joint| joint.parent.is_none())
            .map(|joint| joint.id.clone())
            .collect::<Vec<_>>();
        actual_structural_roots.sort();
        if !valid_ordered_joint_ids(&self.structural_root_ids)
            || self.structural_root_ids != actual_structural_roots
            || !valid_joint_id(&self.root_joint_id)
            || !self
                .structural_root_ids
                .iter()
                .any(|root| root == &self.root_joint_id)
        {
            return Err(AnimationRigSignatureError::Invalid);
        }
        if !valid_ordered_joint_ids(&self.designated_motion_root_ids)
            || self
                .designated_motion_root_ids
                .iter()
                .any(|root| !self.structural_root_ids.contains(root))
            || !valid_ordered_joint_ids(&self.authored_pose_translation_joint_ids)
            || self
                .authored_pose_translation_joint_ids
                .iter()
                .any(|joint| !joints.contains(joint.as_str()))
            || self.designated_motion_root_ids.iter().any(|root| {
                self.authored_pose_translation_joint_ids
                    .iter()
                    .any(|joint| joint == root)
            })
        {
            return Err(AnimationRigSignatureError::Invalid);
        }
        if self.root_convention == AnimationRootConvention::AuthoredRootTranslation
            && !self
                .designated_motion_root_ids
                .iter()
                .any(|root| root == &self.root_joint_id)
        {
            return Err(AnimationRigSignatureError::Invalid);
        }
        for joint in &self.joints {
            let mut seen = BTreeSet::new();
            let mut current = Some(joint.id.as_str());
            while let Some(id) = current {
                if !seen.insert(id) {
                    return Err(AnimationRigSignatureError::Invalid);
                }
                current = self
                    .joints
                    .iter()
                    .find(|candidate| candidate.id == id)
                    .and_then(|candidate| candidate.parent.as_deref());
            }
        }
        Ok(())
    }

    /// Reports whether two importer-derived rigs can be used as a primary
    /// mesh/clip-pack pair.  Translation channels are facts about the clips
    /// carried by each asset, so authored pose identities are intentionally
    /// not part of this structural compatibility check.  The structural
    /// forest and the explicitly declared motion policy must still agree;
    /// accepting either from a name or from whichever asset happens to be
    /// loaded first would make clip binding order-dependent.
    pub fn is_clip_compatible_with(&self, other: &Self) -> bool {
        self.joints == other.joints
            && self.bind_rest_hash == other.bind_rest_hash
            && self.bind_rest_convention == other.bind_rest_convention
            && self.root_convention == other.root_convention
            && self.root_joint_id == other.root_joint_id
            && self.structural_root_ids == other.structural_root_ids
            && self.designated_motion_root_ids == other.designated_motion_root_ids
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationRigSignatureError {
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnimationBindRestConvention {
    LocalMatrixV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimationRigJoint {
    pub id: String,
    pub parent: Option<String>,
}

/// One importer/renderer decoded joint used to derive the canonical
/// `bind_rest_hash`. Matrices are column-major local-rest and inverse-bind
/// values exactly as they cross the GLB boundary.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimationRigFingerprintJoint {
    pub id: String,
    pub parent: Option<String>,
    pub local_rest_matrix: [f64; 16],
    pub inverse_bind_matrix: [f64; 16],
}

/// Canonical SHA-256 of a rig's joints, the `bind_rest_hash` that decides
/// clip compatibility. The canonical form is a JSON array of
/// `[id, parent, local rest…, inverse bind…]` rows sorted by joint id, with
/// every matrix value rounded to six decimals. Stored signatures and golden
/// data depend on this exact form, so it must not change.
pub fn animation_rig_fingerprint(
    joints: &[AnimationRigFingerprintJoint],
) -> Result<String, AnimationRigSignatureError> {
    let mut ordered = joints.to_vec();
    ordered.sort_by(|left, right| left.id.cmp(&right.id));
    let mut ids = BTreeSet::new();
    let mut canonical = String::from("[");
    for (index, joint) in ordered.iter().enumerate() {
        if !valid_joint_id(&joint.id)
            || !ids.insert(joint.id.as_str())
            || joint
                .parent
                .as_ref()
                .is_some_and(|parent| !valid_joint_id(parent))
            || joint
                .local_rest_matrix
                .iter()
                .chain(joint.inverse_bind_matrix.iter())
                .any(|value| !value.is_finite() || value.abs() >= 1e21)
        {
            return Err(AnimationRigSignatureError::Invalid);
        }
        if index != 0 {
            canonical.push(',');
        }
        canonical.push('[');
        push_json_string(&mut canonical, &joint.id);
        canonical.push(',');
        match &joint.parent {
            Some(parent) => push_json_string(&mut canonical, parent),
            None => canonical.push_str("null"),
        }
        for value in joint
            .local_rest_matrix
            .iter()
            .chain(joint.inverse_bind_matrix.iter())
        {
            canonical.push(',');
            push_renderer_rounded_number(&mut canonical, *value)?;
        }
        canonical.push(']');
    }
    canonical.push(']');
    Ok(format!("sha256:{:x}", Sha256::digest(canonical.as_bytes())))
}

fn push_json_string(output: &mut String, value: &str) {
    // Joint identities are exact authored glTF node names. Preserve punctuation
    // and Unicode through the canonical JSON escaping.
    output.push_str(&serde_json::to_string(value).expect("serializing a string cannot fail"));
}

fn push_renderer_rounded_number(
    output: &mut String,
    value: f64,
) -> Result<(), AnimationRigSignatureError> {
    // Six decimals in shortest form (no trailing zeros or point). The GLB import surface is
    // finite f32-derived affine data, so this fixed decimal form is exact in
    // the admitted range and avoids a platform-dependent generic float
    // serializer.
    let rounded = (value * 1_000_000.0).round() / 1_000_000.0;
    if !rounded.is_finite() || rounded.abs() >= 1e21 {
        return Err(AnimationRigSignatureError::Invalid);
    }
    if rounded == 0.0 {
        output.push('0');
    } else if rounded.fract() == 0.0 {
        output.push_str(&format!("{rounded:.0}"));
    } else {
        let mut decimal = format!("{rounded:.6}");
        while decimal.ends_with('0') {
            decimal.pop();
        }
        if decimal.ends_with('.') {
            decimal.pop();
        }
        output.push_str(&decimal);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnimationRootConvention {
    InPlace,
    AuthoredRootTranslation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimationClipPack {
    pub asset: String,
    pub runtime_format: AnimatedMeshRuntimeFormat,
    pub content_hash: String,
    pub rig: AnimationRigSignature,
    pub clips: Vec<AnimationClipDescriptor>,
    pub provenance: AnimationClipPackProvenance,
    /// How its clips bind to the primary's joints.
    #[serde(default, skip_serializing_if = "AnimationClipPackBinding::is_rig")]
    pub binding: AnimationClipPackBinding,
    /// Changes to one joint's translation in named clips, made as the clips
    /// bind: a clip authored for other legs fitted to the primary's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub translation_fits: Vec<AnimationClipTranslationFit>,
}

/// How a clip pack's clips bind to its primary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnimationClipPackBinding {
    /// The pack's rig is the primary's (`is_clip_compatible_with`) and its
    /// channels apply as authored.
    #[default]
    Rig,
    /// The pack names every joint of the primary's rig, on a skeleton whose
    /// rest rotations are the primary's but whose bone lengths may differ.
    /// Rotation channels apply as authored; a translation channel applies
    /// only where it moves, so a joint the clip holds still keeps the
    /// primary's own rest translation. A top joint's channels (no joint
    /// above it) are carried from the frame of the pack's nodes above it to
    /// the primary's: a Z-up export's wrapper binds as its Y-up clip.
    JointNames,
}

impl AnimationClipPackBinding {
    pub fn is_rig(&self) -> bool {
        *self == Self::Rig
    }
}

/// One joint's translation in one clip of a pack, fitted to the primary:
/// each key `t` becomes `scale * t + offset`, per axis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimationClipTranslationFit {
    /// The clip's descriptor id in the pack.
    pub clip: String,
    /// The joint's name.
    pub joint: String,
    pub scale: [f32; 3],
    pub offset: [f32; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimationClipPackProvenance {
    pub producer: String,
    pub source_hash: String,
    pub target_hash: String,
    pub license: String,
}

impl AnimationClipPack {
    pub fn validate(&self) -> Result<(), AnimationClipPackError> {
        if self.asset.trim().is_empty() {
            return Err(AnimationClipPackError::EmptyAsset);
        }
        if !valid_sha256(&self.content_hash) {
            return Err(AnimationClipPackError::EmptyContentHash);
        }
        if self.provenance.producer.trim().is_empty()
            || !valid_sha256(&self.provenance.source_hash)
            || !valid_sha256(&self.provenance.target_hash)
            || self.provenance.license.trim().is_empty()
        {
            return Err(AnimationClipPackError::EmptyProvenance);
        }
        if self.clips.is_empty() {
            return Err(AnimationClipPackError::InvalidClips);
        }
        let mut ids = BTreeSet::new();
        for clip in &self.clips {
            if clip.id.trim().is_empty()
                || !ids.insert(clip.id.as_str())
                || clip
                    .duration_seconds
                    .is_some_and(|value| !value.is_finite() || value <= 0.0)
            {
                return Err(AnimationClipPackError::InvalidClips);
            }
        }
        Ok(())
    }
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .chars()
            .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_uppercase())
}

fn valid_joint_id(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 4_096
}

fn valid_ordered_joint_ids(values: &[String]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
        && values.iter().all(|value| valid_joint_id(value))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnimationClipPackError {
    EmptyAsset,
    EmptyContentHash,
    EmptyProvenance,
    InvalidClips,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimatedMeshAsset {
    pub asset: String,
    pub runtime_format: AnimatedMeshRuntimeFormat,
    pub content_hash: Option<String>,
    pub clips: Vec<AnimationClipDescriptor>,
    /// Optional importer-derived skeleton metadata. Static and unskinned GLBs
    /// retain the established resource shape but cannot serve as clip-pack
    /// association endpoints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig: Option<AnimationRigSignature>,
    #[serde(default)]
    pub clip_packs: Vec<AnimationClipPack>,
    pub default_clip: Option<String>,
    /// Immutable mapping from the Engine-facing dense slot to the material
    /// index in the admitted GLB. This is deliberately distinct from
    /// `material_slots`: embedded GLB materials are not Engine material
    /// assets, and must not be validated as such.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embedded_material_slots: Vec<AnimatedMeshEmbeddedMaterialSlot>,
    pub material_slots: Vec<MeshMaterialSlot>,
    pub bounds: MeshBoundsDescriptor,
    /// Decoded and uploaded off the thread that defines it: its instances
    /// draw once it is ready (`render_wgpu`'s deferred preparation).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
}

impl AnimatedMeshAsset {
    pub fn validate(&self) -> Result<(), AnimatedMeshAssetError> {
        validate_asset_id(&self.asset, RenderAssetKind::AnimatedMesh)
            .map_err(AnimatedMeshAssetError::Asset)?;
        self.bounds
            .validate()
            .map_err(AnimatedMeshAssetError::Bounds)?;
        if self
            .content_hash
            .as_ref()
            .is_some_and(|hash| hash.trim().is_empty())
        {
            return Err(AnimatedMeshAssetError::EmptyContentHash);
        }
        let mut ids = BTreeSet::new();
        for clip in &self.clips {
            if clip.id.trim().is_empty() {
                return Err(AnimatedMeshAssetError::EmptyClipId);
            }
            if !ids.insert(clip.id.as_str()) {
                return Err(AnimatedMeshAssetError::DuplicateClipId {
                    clip: clip.id.clone(),
                });
            }
            if clip
                .duration_seconds
                .is_some_and(|value| !value.is_finite() || value <= 0.0)
            {
                return Err(AnimatedMeshAssetError::InvalidClipDuration {
                    clip: clip.id.clone(),
                });
            }
        }
        let mut pack_assets = BTreeSet::new();
        for pack in &self.clip_packs {
            pack.validate().map_err(AnimatedMeshAssetError::ClipPack)?;
            if !pack_assets.insert(pack.asset.as_str()) {
                return Err(AnimatedMeshAssetError::DuplicateClipPack {
                    asset: pack.asset.clone(),
                });
            }
            for clip in &pack.clips {
                if ids.contains(clip.id.as_str()) {
                    return Err(AnimatedMeshAssetError::EffectiveClipCollision {
                        clip: clip.id.clone(),
                    });
                }
                ids.insert(clip.id.as_str());
            }
        }
        if self
            .default_clip
            .as_ref()
            .is_some_and(|clip| !ids.contains(clip.as_str()))
        {
            return Err(AnimatedMeshAssetError::DefaultClipMissing {
                clip: self.default_clip.clone().unwrap_or_default(),
            });
        }
        validate_animated_embedded_material_slots(&self.embedded_material_slots)
            .map_err(AnimatedMeshAssetError::EmbeddedMaterialSlot)?;
        validate_slots(&self.material_slots).map_err(AnimatedMeshAssetError::MaterialSlot)
    }
}

/// A deterministic Engine-facing material slot for an admitted GLB resource.
///
/// `slot` is dense and stable for the exact admitted source. The renderer
/// resolves `source_material_slot` as the glTF material index a primitive
/// references, never by scene traversal order. A separate future appearance override
/// may target `slot`; this mapping does not create an Engine material asset or
/// override behavior by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimatedMeshEmbeddedMaterialSlot {
    pub slot: u16,
    pub source_material_slot: u16,
}

pub fn validate_animated_embedded_material_slots(
    slots: &[AnimatedMeshEmbeddedMaterialSlot],
) -> Result<(), AnimatedMeshEmbeddedMaterialSlotError> {
    let mut source_slots = BTreeSet::new();
    for (expected_slot, binding) in slots.iter().enumerate() {
        let expected_slot = u16::try_from(expected_slot)
            .expect("animated GLB admission bounds material slots to u16");
        if binding.slot != expected_slot {
            return Err(AnimatedMeshEmbeddedMaterialSlotError::NonDense {
                expected: expected_slot,
                actual: binding.slot,
            });
        }
        if !source_slots.insert(binding.source_material_slot) {
            return Err(AnimatedMeshEmbeddedMaterialSlotError::DuplicateSource {
                source_material_slot: binding.source_material_slot,
            });
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnimatedMeshEmbeddedMaterialSlotError {
    NonDense { expected: u16, actual: u16 },
    DuplicateSource { source_material_slot: u16 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnimatedMeshAssetError {
    Asset(RenderAssetError),
    Bounds(MeshDescriptorError),
    EmptyContentHash,
    EmptyClipId,
    DuplicateClipId { clip: String },
    InvalidClipDuration { clip: String },
    ClipPack(AnimationClipPackError),
    DuplicateClipPack { asset: String },
    EffectiveClipCollision { clip: String },
    DefaultClipMissing { clip: String },
    EmbeddedMaterialSlot(AnimatedMeshEmbeddedMaterialSlotError),
    MaterialSlot(MeshMaterialSlotError),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimatedMeshInspection {
    pub wireframe: bool,
    pub matte: bool,
    pub whole_voxel_normals: bool,
    /// Nonzero product-selected correlation. A changed value requests world-space posed bounds.
    pub bounds_request: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimatedMeshInstanceDescriptor {
    #[serde(default)]
    pub inspection: AnimatedMeshInspection,
    /// How its Gaussian splats draw, if its mesh has any.
    #[serde(default, skip_serializing_if = "SplatAppearance::is_default")]
    pub splat: SplatAppearance,
    /// The tints of its splats' Gaussian groups (`_GROUP`), at most
    /// `SPLAT_GROUP_TINTS_MAX`, each a different group.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub splat_groups: Vec<SplatGroupTint>,
    /// A product shader's value for this instance alone
    /// (`Surface.instance_parameter`), zero until set.
    #[serde(default, skip_serializing_if = "is_zero_vec4")]
    pub instance_parameter: [f32; 4],
    pub asset: String,
    pub transform: Transform,
    pub visible: bool,
    pub material_overrides: Vec<MeshMaterialSlot>,
    pub playback: Option<AnimatedMeshPlaybackCommand>,
    /// A prior playback still fading out under `playback`, carried to a
    /// renderer built from the retained world so it draws what the renderer
    /// it replaces drew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_fade: Option<crate::PlaybackFade>,
    pub metadata: RenderMetadata,
    /// The layer a root instance draws in; children take their root's.
    #[serde(default, skip_serializing_if = "crate::RenderLayer::is_scene")]
    pub layer: crate::RenderLayer,
    /// Whether the instance's parts cast shadows (`Cast` by default).
    #[serde(default, skip_serializing_if = "crate::ShadowCasting::is_cast")]
    pub shadow_casting: crate::ShadowCasting,
}

/// How an animated instance's Gaussian splats draw
/// (`docs/splat-characters.md`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplatAppearance {
    /// Scales their colour in linear light: (1, 1, 1) draws them as baked.
    pub multiplier: [f32; 3],
    /// Drawn on a screen-pixel grid: the figure is drawn smooth, then cut
    /// into square blocks of this many output pixels on a grid anchored at
    /// the projection of the instance's origin, each block the
    /// coverage-weighted average of the figure under it in display space.
    /// 0 draws it as it is; at most `PARTS_RIG_PIXEL_GRID_MAX`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pixel_grid: u32,
    /// The share of a block the figure must cover for the block to draw,
    /// above 0 and at most 1; unread without a pixel grid.
    #[serde(default = "half")]
    pub pixel_coverage: f32,
    /// Linear colours each block takes the nearest of, by their sRGB
    /// values; none keeps the blocks' own colours. Needs a pixel grid; at
    /// most `PARTS_RIG_PALETTE_MAX`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub palette: Vec<[f32; 3]>,
    /// Poses a second its clips are posed at, their time stepping by whole
    /// steps of Engine time; 0 poses at every call that moves time.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub pose_rate: f32,
    /// Lit by the world's lights, the baked colour taken as the albedo, or
    /// unlit (as baked, scaled by the multiplier).
    #[serde(default, skip_serializing_if = "SplatLighting::is_unlit")]
    pub lighting: SplatLighting,
    /// Lit: the share of the baked colour kept however dark the light, 0
    /// to 1; unread unlit.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub light_floor: f32,
    /// How it casts into the shadow maps of lights that request them,
    /// while the instance's `shadow_casting` casts: not at all (the
    /// default), as its own Gaussians, or as an ellipsoid per joint.
    #[serde(default, skip_serializing_if = "SplatShadowCaster::is_none")]
    pub shadow_caster: SplatShadowCaster,
    /// Camera distance in metres where the splat layer begins fading out over
    /// a co-located base mesh (weight 1 up to `fade_near`). Ignored when
    /// `fade_far <= fade_near` (the default: 0, 0 draws splats at every
    /// distance).
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub fade_near: f32,
    /// Camera distance in metres where the splat layer finishes fading out
    /// (weight 0 from `fade_far` on, skipping splat projection, sort and draw
    /// completely).
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub fade_far: f32,
    /// Metres to pull splat depth testing and Hi-Z occlusion forward toward
    /// the camera in view space so surface detail splats sit cleanly over a
    /// full-surface base mesh without Z-fighting while back-face splats stay
    /// occluded; 0 disables the bias.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub surface_bias: f32,
    /// A lit figure reads each Gaussian's occlusion, roughness and
    /// metalness from its `_ALBEDO` alpha byte (#11211 experiment): the high
    /// nibble occlusion (0 enclosed .. 15 open), bits 3..1 roughness, bit 0
    /// metal. Off: occlusion 1, roughness 1, not metal.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub material: bool,
    /// Close up (#11211): within `close_near` metres the surface bias is
    /// `close_bias`, easing back to `surface_bias` by `close_far`, so near
    /// the camera the splats draw over their own base mesh, which only fills
    /// what they leave open. `close_far` at or below `close_near` is off.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub close_near: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub close_far: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub close_bias: f32,
    /// A lit figure's diffuse light wraps this far past the terminator, 0
    /// to 1: each light reaches a surface turned up to this cosine away
    /// from it, falling off smoothly, as light reaches into skin and cloth.
    /// 0 is the plain cosine.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub diffuse_wrap: f32,
    /// How see-through the finished figure is, 0 to 1: 0 draws it as it
    /// is, 1 not at all. Above 0 the figure, its base mesh drawn in its
    /// layer before its splats and without its core, draws as it would
    /// opaque, then is blended over the world at `1 - transparency`,
    /// writing no depth or motion.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub transparency: f32,
}

/// The most a splat surface bias or close bias pulls the splats toward the
/// camera, in metres: further, they would draw through whatever stands in
/// front of the figure.
pub const SPLAT_SURFACE_BIAS_MAX: f32 = 0.5;

/// The most Gaussian groups one splat instance tints at once.
pub const SPLAT_GROUP_TINTS_MAX: usize = 8;

/// One Gaussian group's tint on a splat instance
/// (`docs/splat-characters.md`): each Gaussian whose `_GROUP` is `group`
/// draws `lerp(baked, target, weight)`, before lighting and the pixel grid,
/// its opacity as baked.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplatGroupTint {
    /// 1 to 255.
    pub group: u8,
    /// sRGB-encoded display colour, as `_COLOR`, 0 to 1.
    pub target: [f32; 3],
    /// Above 0 and at most 1.
    pub weight: f32,
}

impl SplatGroupTint {
    /// Why a tint is refused: group 0 (no group), or a target or weight
    /// outside 0 to 1. A weight of 0 is the request that clears a tint.
    pub fn refusal(&self) -> Option<&'static str> {
        if self.group == 0 {
            return Some("splat Gaussian groups are 1 to 255; 0 is no group");
        }
        if !self
            .target
            .iter()
            .chain([&self.weight])
            .all(|value| (0.0..=1.0).contains(value))
        {
            return Some("a splat group tint's target and weight are from 0 to 1");
        }
        None
    }
}

/// How a splat instance casts shadows (`docs/splat-characters.md`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SplatShadowCaster {
    /// It casts nothing.
    #[default]
    None,
    /// Its Gaussians, re-projected for each shadow layer and cut where
    /// their alpha falls under 0.3: its own silhouette.
    Splats,
    /// An ellipsoid around the Gaussians each joint carries, posed with the
    /// joint: a smooth stand-in, cheap at any count.
    Ellipsoids,
    /// Its matte inset core, the figure's own shape at a mesh's cost; a
    /// figure without a core casts nothing.
    Core,
}

impl SplatShadowCaster {
    pub fn is_none(&self) -> bool {
        *self == Self::None
    }
}

/// How a splat instance's colour meets the world's light
/// (`docs/splat-characters.md`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SplatLighting {
    /// As baked, scaled by the multiplier.
    #[default]
    Unlit,
    /// Lit per pixel by the world's lights where its Gaussians blend: the
    /// sun through its cascades, clustered lights, ambient light and the
    /// sky.
    Lit,
}

impl SplatLighting {
    pub fn is_unlit(&self) -> bool {
        *self == Self::Unlit
    }
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

fn is_zero_vec4(value: &[f32; 4]) -> bool {
    *value == [0.0; 4]
}

fn is_zero_f32(value: &f32) -> bool {
    *value == 0.0
}

fn half() -> f32 {
    0.5
}

impl Default for SplatAppearance {
    fn default() -> Self {
        Self {
            multiplier: [1.0; 3],
            pixel_grid: 0,
            pixel_coverage: half(),
            palette: Vec::new(),
            pose_rate: 0.0,
            lighting: SplatLighting::Unlit,
            light_floor: 0.0,
            shadow_caster: SplatShadowCaster::None,
            fade_near: 0.0,
            fade_far: 0.0,
            surface_bias: 0.0,
            material: false,
            close_near: 0.0,
            close_far: 0.0,
            close_bias: 0.0,
            diffuse_wrap: 0.0,
            transparency: 0.0,
        }
    }
}

impl SplatAppearance {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether it draws see-through: `transparency` above 0.
    pub fn see_through(&self) -> bool {
        self.transparency > 0.0
    }

    /// Why it is refused: a multiplier that is not finite or is negative, a
    /// pixel grid past its most or with a coverage outside (0, 1], or a
    /// palette past its most, without a grid, or with a colour that is not
    /// finite or is negative, a pose rate that is not finite or is
    /// negative, or a light floor, diffuse wrap or transparency outside 0
    /// to 1.
    pub fn refusal(&self) -> Option<&'static str> {
        if !self
            .multiplier
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0)
        {
            return Some("a splat multiplier is finite and not negative");
        }
        if self.pixel_grid > crate::PARTS_RIG_PIXEL_GRID_MAX
            || (self.pixel_grid > 0 && !(self.pixel_coverage > 0.0 && self.pixel_coverage <= 1.0))
        {
            return Some(
                "a splat pixel grid is at most 16 pixels, its coverage above 0 and at most 1",
            );
        }
        if self.palette.len() > crate::PARTS_RIG_PALETTE_MAX
            || (!self.palette.is_empty() && self.pixel_grid == 0)
            || self
                .palette
                .iter()
                .flatten()
                .any(|value| !(value.is_finite() && *value >= 0.0))
        {
            return Some(
                "a splat palette has at most 256 finite, non-negative colours and needs a pixel grid",
            );
        }
        if !(self.pose_rate.is_finite() && self.pose_rate >= 0.0) {
            return Some("a splat pose rate is finite and not negative");
        }
        if !(0.0..=1.0).contains(&self.light_floor) {
            return Some("a splat light floor is from 0 to 1");
        }
        if !(0.0..=1.0).contains(&self.diffuse_wrap) {
            return Some("a splat diffuse wrap is from 0 to 1");
        }
        if !(0.0..=1.0).contains(&self.transparency) {
            return Some("a splat transparency is from 0 to 1");
        }
        if !(self.fade_near.is_finite()
            && self.fade_near >= 0.0
            && self.fade_far.is_finite()
            && self.fade_far >= 0.0)
            || (self.fade_far > 0.0 && self.fade_far <= self.fade_near)
        {
            return Some("a splat distance fade takes finite non-negative near and far metres, with far above near (or 0 to disable)");
        }
        if !((0.0..=SPLAT_SURFACE_BIAS_MAX).contains(&self.surface_bias)
            && (0.0..=SPLAT_SURFACE_BIAS_MAX).contains(&self.close_bias))
        {
            return Some("a splat surface bias and close bias are from 0 to 0.5 metres");
        }
        if !(self.close_near.is_finite()
            && self.close_near >= 0.0
            && self.close_far.is_finite()
            && self.close_far >= 0.0)
            || (self.close_far > 0.0 && self.close_far <= self.close_near)
        {
            return Some("a splat close curve takes finite non-negative near and far metres, with far above near (or 0 to disable)");
        }
        None
    }
}

impl AnimatedMeshInstanceDescriptor {
    pub fn validate(&self) -> Result<(), AnimatedMeshInstanceError> {
        validate_asset_id(&self.asset, RenderAssetKind::AnimatedMesh)
            .map_err(AnimatedMeshInstanceError::Asset)?;
        validate_slots(&self.material_overrides)
            .map_err(AnimatedMeshInstanceError::MaterialSlot)?;
        if let Some(playback) = &self.playback {
            playback
                .validate()
                .map_err(AnimatedMeshInstanceError::Playback)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnimatedMeshInstanceError {
    Asset(RenderAssetError),
    MaterialSlot(MeshMaterialSlotError),
    Playback(AnimatedMeshPlaybackError),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AnimatedMeshPlaybackCommand {
    Play {
        clip: String,
        r#loop: AnimationLoopMode,
        speed: f32,
        weight: f32,
        restart: bool,
        fade_seconds: Option<f32>,
        /// An Engine-captured offset used when a retained playback is
        /// reconstructed on a fresh renderer. Product calls leave this as
        /// `None`; the canonical presentation timeline materializes it only
        /// for a baseline.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_offset_seconds: Option<f64>,
        /// Where the clip starts, as a fraction of its length (0 or more),
        /// ahead of `start_offset_seconds`; a looping clip wraps. A `Play` of
        /// the clip already playing, without `restart`, continues it instead.
        #[serde(default, skip_serializing_if = "is_zero_f32")]
        start_normalized_time: f32,
        /// Start the reconstructed action at its retained offset but leave it
        /// paused. This avoids replaying a prior pause command during a
        /// baseline installation.
        #[serde(default)]
        start_paused: bool,
    },
    Stop {
        fade_seconds: Option<f32>,
    },
    /// Hold this instance at one exact point in a named clip. This is
    /// presentation playback only: callers retain all animation policy.
    Sample {
        clip: String,
        normalized_time: f32,
    },
    /// Hold a blended set of clips at exact Engine-derived sample times. This
    /// is a retained frozen pose for captures and baselines, not a controller
    /// or a browser-side animation policy.
    SamplePose {
        clips: Vec<AnimatedMeshClipPose>,
    },
    Pause,
    Resume,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimatedMeshClipPose {
    pub clip: String,
    pub time_seconds: f64,
    pub weight: f32,
}

impl AnimatedMeshPlaybackCommand {
    pub fn validate(&self) -> Result<(), AnimatedMeshPlaybackError> {
        match self {
            Self::Play {
                clip,
                speed,
                weight,
                fade_seconds,
                start_offset_seconds,
                start_normalized_time,
                ..
            } => {
                if clip.trim().is_empty() {
                    return Err(AnimatedMeshPlaybackError::EmptyClip);
                }
                if !speed.is_finite() || *speed <= 0.0 {
                    return Err(AnimatedMeshPlaybackError::InvalidSpeed);
                }
                if !weight.is_finite() || !(0.0..=1.0).contains(weight) {
                    return Err(AnimatedMeshPlaybackError::InvalidWeight);
                }
                if start_offset_seconds.is_some_and(|value| !value.is_finite() || value < 0.0) {
                    return Err(AnimatedMeshPlaybackError::InvalidStartOffset);
                }
                if !start_normalized_time.is_finite() || *start_normalized_time < 0.0 {
                    return Err(AnimatedMeshPlaybackError::InvalidNormalizedTime);
                }
                validate_fade(*fade_seconds)
            }
            Self::Stop { fade_seconds } => validate_fade(*fade_seconds),
            Self::Sample {
                clip,
                normalized_time,
            } => {
                if clip.trim().is_empty() {
                    return Err(AnimatedMeshPlaybackError::EmptyClip);
                }
                if !normalized_time.is_finite() || !(0.0..=1.0).contains(normalized_time) {
                    return Err(AnimatedMeshPlaybackError::InvalidNormalizedTime);
                }
                Ok(())
            }
            Self::SamplePose { clips } => validate_animated_mesh_pose(clips),
            Self::Pause | Self::Resume => Ok(()),
        }
    }
}

fn validate_animated_mesh_pose(
    clips: &[AnimatedMeshClipPose],
) -> Result<(), AnimatedMeshPlaybackError> {
    // The renderer blends the weights as a weighted average and mixes a
    // total below 1 toward the rest pose (render-wgpu `animated.rs`), so they
    // need not sum to 1.
    if clips.is_empty() {
        return Err(AnimatedMeshPlaybackError::InvalidPose);
    }
    let mut names = BTreeSet::new();
    for clip in clips {
        if clip.clip.trim().is_empty() || !names.insert(&clip.clip) {
            return Err(AnimatedMeshPlaybackError::InvalidPose);
        }
        if !clip.time_seconds.is_finite() || clip.time_seconds < 0.0 {
            return Err(AnimatedMeshPlaybackError::InvalidPose);
        }
        if !clip.weight.is_finite() || clip.weight < 0.0 {
            return Err(AnimatedMeshPlaybackError::InvalidPose);
        }
    }
    Ok(())
}

fn validate_fade(fade: Option<f32>) -> Result<(), AnimatedMeshPlaybackError> {
    if fade.is_some_and(|value| !value.is_finite() || value < 0.0) {
        return Err(AnimatedMeshPlaybackError::InvalidFade);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimatedMeshPlaybackError {
    EmptyClip,
    InvalidSpeed,
    InvalidWeight,
    InvalidFade,
    InvalidStartOffset,
    InvalidTimelineTime,
    InvalidNormalizedTime,
    InvalidPose,
}

/// Canonical retained state for direct animated-mesh playback. It turns
/// commands into a reconstructible position on an Engine-owned timeline;
/// renderers receive one current command and do not replay history.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AnimatedMeshPlaybackTimeline {
    #[default]
    Unset,
    Playing {
        clip: String,
        r#loop: AnimationLoopMode,
        speed: f32,
        weight: f32,
        base_offset_seconds: f64,
        anchor_seconds: f64,
        /// The start point as a fraction of the clip's length, added to the
        /// offset where the clip's length is known.
        #[serde(default, skip_serializing_if = "is_zero_f32")]
        start_normalized_time: f32,
    },
    Paused {
        clip: String,
        r#loop: AnimationLoopMode,
        speed: f32,
        weight: f32,
        offset_seconds: f64,
        #[serde(default, skip_serializing_if = "is_zero_f32")]
        start_normalized_time: f32,
    },
    Sampled {
        clip: String,
        normalized_time: f32,
    },
    Stopped,
}

impl AnimatedMeshPlaybackTimeline {
    /// Applies one direct command at a time supplied by Rust-admitted update
    /// facts. `now_seconds` is the canonical presentation timeline, never a
    /// browser clock or product-maintained timer.
    pub fn apply_command(
        &mut self,
        command: &AnimatedMeshPlaybackCommand,
        now_seconds: f64,
    ) -> Result<(), AnimatedMeshPlaybackError> {
        command.validate()?;
        validate_playback_timeline_time(now_seconds)?;
        match command {
            AnimatedMeshPlaybackCommand::Play {
                clip,
                r#loop,
                speed,
                weight,
                restart,
                start_offset_seconds,
                start_normalized_time,
                start_paused,
                ..
            } => {
                // A clip already playing, played again without a restart,
                // continues where it is.
                let continued = match self {
                    Self::Playing {
                        clip: current_clip,
                        base_offset_seconds,
                        anchor_seconds,
                        speed: current_speed,
                        start_normalized_time,
                        ..
                    } if !restart && current_clip == clip => Some((
                        *base_offset_seconds
                            + (now_seconds - *anchor_seconds) * f64::from(*current_speed),
                        *start_normalized_time,
                    )),
                    Self::Paused {
                        clip: current_clip,
                        offset_seconds,
                        start_normalized_time,
                        ..
                    } if !restart && current_clip == clip => {
                        Some((*offset_seconds, *start_normalized_time))
                    }
                    _ => None,
                };
                let (offset_seconds, start_normalized_time) =
                    match (start_offset_seconds, continued) {
                        (Some(offset), _) => (*offset, *start_normalized_time),
                        (None, Some(continued)) => continued,
                        (None, None) => (0.0, *start_normalized_time),
                    };
                if *start_paused {
                    *self = Self::Paused {
                        clip: clip.clone(),
                        r#loop: *r#loop,
                        speed: *speed,
                        weight: *weight,
                        offset_seconds,
                        start_normalized_time,
                    };
                } else {
                    *self = Self::Playing {
                        clip: clip.clone(),
                        r#loop: *r#loop,
                        speed: *speed,
                        weight: *weight,
                        base_offset_seconds: offset_seconds,
                        anchor_seconds: now_seconds,
                        start_normalized_time,
                    };
                }
            }
            AnimatedMeshPlaybackCommand::Pause => {
                if let Self::Playing {
                    clip,
                    r#loop,
                    speed,
                    weight,
                    base_offset_seconds,
                    anchor_seconds,
                    start_normalized_time,
                } = self
                {
                    *self = Self::Paused {
                        clip: clip.clone(),
                        r#loop: *r#loop,
                        speed: *speed,
                        weight: *weight,
                        offset_seconds: *base_offset_seconds
                            + (now_seconds - *anchor_seconds) * f64::from(*speed),
                        start_normalized_time: *start_normalized_time,
                    };
                }
            }
            AnimatedMeshPlaybackCommand::Resume => {
                if let Self::Paused {
                    clip,
                    r#loop,
                    speed,
                    weight,
                    offset_seconds,
                    start_normalized_time,
                } = self
                {
                    *self = Self::Playing {
                        clip: clip.clone(),
                        r#loop: *r#loop,
                        speed: *speed,
                        weight: *weight,
                        base_offset_seconds: *offset_seconds,
                        anchor_seconds: now_seconds,
                        start_normalized_time: *start_normalized_time,
                    };
                }
            }
            AnimatedMeshPlaybackCommand::Sample {
                clip,
                normalized_time,
            } => {
                *self = Self::Sampled {
                    clip: clip.clone(),
                    normalized_time: *normalized_time,
                };
            }
            AnimatedMeshPlaybackCommand::SamplePose { .. } => {
                // A frozen pose is already a complete retained realization;
                // it has no resumable direct-playback continuation.
                *self = Self::Unset;
            }
            AnimatedMeshPlaybackCommand::Stop { .. } => *self = Self::Stopped,
        }
        Ok(())
    }

    /// Materializes the retained current state for a new renderer. Fade
    /// history deliberately does not cross this boundary: a new realization
    /// starts from the settled current position.
    pub fn snapshot_command(
        &self,
        now_seconds: f64,
    ) -> Result<Option<AnimatedMeshPlaybackCommand>, AnimatedMeshPlaybackError> {
        validate_playback_timeline_time(now_seconds)?;
        Ok(match self {
            Self::Unset => None,
            Self::Playing {
                clip,
                r#loop,
                speed,
                weight,
                base_offset_seconds,
                anchor_seconds,
                start_normalized_time,
            } => Some(AnimatedMeshPlaybackCommand::Play {
                clip: clip.clone(),
                r#loop: *r#loop,
                speed: *speed,
                weight: *weight,
                restart: true,
                fade_seconds: None,
                start_offset_seconds: Some(
                    *base_offset_seconds + (now_seconds - *anchor_seconds) * f64::from(*speed),
                ),
                start_normalized_time: *start_normalized_time,
                start_paused: false,
            }),
            Self::Paused {
                clip,
                r#loop,
                speed,
                weight,
                offset_seconds,
                start_normalized_time,
            } => Some(AnimatedMeshPlaybackCommand::Play {
                clip: clip.clone(),
                r#loop: *r#loop,
                speed: *speed,
                weight: *weight,
                restart: true,
                fade_seconds: None,
                start_offset_seconds: Some(*offset_seconds),
                start_normalized_time: *start_normalized_time,
                start_paused: true,
            }),
            Self::Sampled {
                clip,
                normalized_time,
            } => Some(AnimatedMeshPlaybackCommand::Sample {
                clip: clip.clone(),
                normalized_time: *normalized_time,
            }),
            Self::Stopped => Some(AnimatedMeshPlaybackCommand::Stop { fade_seconds: None }),
        })
    }
}

fn validate_playback_timeline_time(now_seconds: f64) -> Result<(), AnimatedMeshPlaybackError> {
    if !now_seconds.is_finite() || now_seconds < 0.0 {
        return Err(AnimatedMeshPlaybackError::InvalidTimelineTime);
    }
    Ok(())
}

/// Each slot names a material. A slot listed twice draws with its last
/// entry.
pub(crate) fn validate_slots(slots: &[MeshMaterialSlot]) -> Result<(), MeshMaterialSlotError> {
    for slot in slots {
        slot.validate()
            .map_err(|source| MeshMaterialSlotError::InvalidMaterial {
                slot: slot.slot,
                source,
            })?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeshMaterialSlotError {
    InvalidMaterial { slot: u16, source: RenderAssetError },
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triangle() -> MeshPayloadDescriptor {
        MeshPayloadDescriptor {
            texture_space: None,
            distance_field: None,
            layout: MeshBufferLayout {
                vertex_count: 3,
                index_count: 3,
                index_width: MeshIndexWidth::U32,
                attributes: vec![
                    MeshAttribute {
                        name: MeshAttributeName::Position,
                        components: 3,
                        kind: MeshAttributeKind::F32,
                    },
                    MeshAttribute {
                        name: MeshAttributeName::Normal,
                        components: 3,
                        kind: MeshAttributeKind::F32,
                    },
                ],
            },
            groups: vec![MeshGroupDescriptor {
                material_slot: 0,
                start: 0,
                count: 3,
            }],
            bounds: MeshBoundsDescriptor {
                min: [0.0, 0.0, 0.0],
                max: [1.0, 1.0, 0.0],
            },
            source: MeshPayloadSource::Inline {
                positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].into(),
                normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0].into(),
                uvs: None,
                colors: None,
                indices: vec![0, 1, 2].into(),
            },
            provenance: MeshProvenance::StaticAsset,
            layer_weights: None,
            layer_palette: Vec::new(),
            billboard: false,
            vertex_occlusion: false,
            morph: None,
            product_data: None,
            water_bed: None,
        }
    }

    #[test]
    fn shared_mesh_payload_validation_is_source_agnostic() {
        let payload = triangle();
        assert_eq!(payload.validate(), Ok(()));
        let asset = StaticMeshAsset {
            asset: "mesh/triangle".to_string(),
            payload,
            material_slots: vec![MeshMaterialSlot {
                slot: 0,
                material: "material/plain".to_string(),
            }],
            collision: MeshCollisionPolicy::AabbFallback,
            deferred: false,
        };
        assert_eq!(asset.validate(), Ok(()));
        assert!(matches!(
            asset.resolve_collision(),
            CollisionResolution::Aabb { .. }
        ));
    }

    #[test]
    fn embedded_animated_material_slots_are_dense_and_source_unique() {
        assert_eq!(
            validate_animated_embedded_material_slots(&[
                AnimatedMeshEmbeddedMaterialSlot {
                    slot: 0,
                    source_material_slot: 3,
                },
                AnimatedMeshEmbeddedMaterialSlot {
                    slot: 1,
                    source_material_slot: 7,
                },
            ]),
            Ok(())
        );
        assert!(matches!(
            validate_animated_embedded_material_slots(&[AnimatedMeshEmbeddedMaterialSlot {
                slot: 1,
                source_material_slot: 3,
            }]),
            Err(AnimatedMeshEmbeddedMaterialSlotError::NonDense { .. })
        ));
        assert!(matches!(
            validate_animated_embedded_material_slots(&[
                AnimatedMeshEmbeddedMaterialSlot {
                    slot: 0,
                    source_material_slot: 3,
                },
                AnimatedMeshEmbeddedMaterialSlot {
                    slot: 1,
                    source_material_slot: 3,
                },
            ]),
            Err(AnimatedMeshEmbeddedMaterialSlotError::DuplicateSource { .. })
        ));
    }

    #[test]
    fn animation_rig_fingerprint_matches_the_canonical_golden() {
        let identity = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        let mut root_a_rest = identity;
        root_a_rest[12] = 0.123_456_74_f32 as f64;
        root_a_rest[13] = -0.765_432_2_f32 as f64;
        let mut root_b_inverse_bind = identity;
        root_b_inverse_bind[12] = -1.234_567_8_f32 as f64;
        root_b_inverse_bind[13] = 0.333_333_34_f32 as f64;
        let fingerprint = animation_rig_fingerprint(&[
            AnimationRigFingerprintJoint {
                id: "RootB".to_owned(),
                parent: None,
                local_rest_matrix: identity,
                inverse_bind_matrix: root_b_inverse_bind,
            },
            AnimationRigFingerprintJoint {
                id: "RootA".to_owned(),
                parent: None,
                local_rest_matrix: root_a_rest,
                inverse_bind_matrix: identity,
            },
        ])
        .expect("finite named matrices are canonicalizable");
        assert_eq!(
            fingerprint,
            "sha256:7d1cd48c239af954230c7eb699b1255577ef1ce709f9b9d22a74b6249a20592f"
        );
    }

    #[test]
    fn rig_signature_allows_a_joint_forest_with_one_designated_root() {
        let signature = AnimationRigSignature {
            joints: vec![
                AnimationRigJoint {
                    id: "RootA".to_owned(),
                    parent: None,
                },
                AnimationRigJoint {
                    id: "RootB".to_owned(),
                    parent: None,
                },
            ],
            bind_rest_hash:
                "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            bind_rest_convention: AnimationBindRestConvention::LocalMatrixV1,
            root_convention: AnimationRootConvention::InPlace,
            root_joint_id: "RootB".to_owned(),
            structural_root_ids: vec!["RootA".to_owned(), "RootB".to_owned()],
            designated_motion_root_ids: vec!["RootB".to_owned()],
            authored_pose_translation_joint_ids: Vec::new(),
        };
        assert_eq!(signature.validate(), Ok(()));
    }

    #[test]
    fn clip_compatibility_ignores_asset_specific_authored_pose_channels() {
        let hash = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let primary = AnimationRigSignature {
            joints: vec![
                AnimationRigJoint {
                    id: "RootA".to_owned(),
                    parent: None,
                },
                AnimationRigJoint {
                    id: "RootB".to_owned(),
                    parent: None,
                },
            ],
            bind_rest_hash: hash.to_owned(),
            bind_rest_convention: AnimationBindRestConvention::LocalMatrixV1,
            root_convention: AnimationRootConvention::InPlace,
            root_joint_id: "RootA".to_owned(),
            structural_root_ids: vec!["RootA".to_owned(), "RootB".to_owned()],
            designated_motion_root_ids: Vec::new(),
            authored_pose_translation_joint_ids: vec!["RootA".to_owned()],
        };
        let mut clip_pack = primary.clone();
        clip_pack.authored_pose_translation_joint_ids = vec!["RootB".to_owned()];

        assert_eq!(primary.validate(), Ok(()));
        assert_eq!(clip_pack.validate(), Ok(()));
        assert!(primary.is_clip_compatible_with(&clip_pack));

        clip_pack.designated_motion_root_ids = vec!["RootB".to_owned()];
        clip_pack.root_convention = AnimationRootConvention::AuthoredRootTranslation;
        clip_pack.root_joint_id = "RootB".to_owned();
        clip_pack.authored_pose_translation_joint_ids.clear();
        assert!(!primary.is_clip_compatible_with(&clip_pack));
    }

    #[test]
    fn trimesh_collision_resolves_the_exact_validated_payload() {
        let payload = triangle();
        let asset = StaticMeshAsset {
            asset: "mesh/ramp".to_string(),
            payload: payload.clone(),
            material_slots: vec![MeshMaterialSlot {
                slot: 0,
                material: "material/plain".to_string(),
            }],
            collision: MeshCollisionPolicy::Trimesh,
            deferred: false,
        };
        assert_eq!(asset.validate(), Ok(()));
        assert_eq!(
            asset.resolve_collision(),
            CollisionResolution::Trimesh {
                payload: Box::new(payload)
            }
        );
    }

    #[test]
    fn group_gaps_are_rejected_instead_of_only_counted() {
        let mut payload = triangle();
        payload.groups[0].start = 1;
        assert_eq!(
            payload.validate(),
            Err(MeshDescriptorError::GroupsDoNotTile {
                expected_start: 0,
                actual_start: 1,
            })
        );
    }

    #[test]
    fn voxel_uv_stream_must_match_layout_length_finiteness_and_exact_range() {
        let mut payload = triangle();
        payload.provenance = MeshProvenance::VoxelObject;
        payload.layout.attributes.push(MeshAttribute {
            name: MeshAttributeName::Uv,
            components: 2,
            kind: MeshAttributeKind::F32,
        });
        assert_eq!(
            payload.validate(),
            Err(MeshDescriptorError::OptionalAttributeSourceMismatch {
                name: MeshAttributeName::Uv,
            })
        );

        if let MeshPayloadSource::Inline { uvs, .. } = &mut payload.source {
            *uvs = Some(vec![0.0; 5].into());
        }
        assert!(matches!(
            payload.validate(),
            Err(MeshDescriptorError::AttributeLengthMismatch {
                name: MeshAttributeName::Uv,
                ..
            })
        ));
        if let MeshPayloadSource::Inline { uvs, .. } = &mut payload.source {
            *uvs = Some(vec![0.0, 0.0, 1.0, 0.0, f32::NAN, 1.0].into());
        }
        assert_eq!(
            payload.validate(),
            Err(MeshDescriptorError::NonFiniteAttribute)
        );
        if let MeshPayloadSource::Inline { uvs, .. } = &mut payload.source {
            *uvs = Some(
                vec![
                    0.0,
                    0.0,
                    1.0,
                    0.0,
                    0.0,
                    MAX_EXACT_VOXEL_TILE_COORDINATE + 2.0,
                ]
                .into(),
            );
        }
        assert_eq!(
            payload.validate(),
            Err(MeshDescriptorError::VoxelTileCoordinateOutOfRange)
        );
        if let MeshPayloadSource::Inline { uvs, .. } = &mut payload.source {
            *uvs = Some(vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0].into());
        }
        assert_eq!(payload.validate(), Ok(()));
    }

    #[test]
    fn animation_clip_pack_preserves_authored_joint_names() {
        let hash = format!("sha256:{}", "a".repeat(64));
        let mut pack = AnimationClipPack {
            asset: "animation-clip-pack/test".to_owned(),
            runtime_format: AnimatedMeshRuntimeFormat::Glb,
            content_hash: hash.clone(),
            rig: AnimationRigSignature {
                joints: vec![AnimationRigJoint {
                    id: "Root".to_owned(),
                    parent: None,
                }],
                bind_rest_hash: hash.clone(),
                bind_rest_convention: AnimationBindRestConvention::LocalMatrixV1,
                root_convention: AnimationRootConvention::InPlace,
                root_joint_id: "Root".to_owned(),
                structural_root_ids: vec!["Root".to_owned()],
                designated_motion_root_ids: Vec::new(),
                authored_pose_translation_joint_ids: Vec::new(),
            },
            clips: vec![AnimationClipDescriptor {
                id: "idle".to_owned(),
                name: Some("idle".to_owned()),
                duration_seconds: Some(1.0),
            }],
            provenance: AnimationClipPackProvenance {
                producer: "fixture".to_owned(),
                source_hash: hash.clone(),
                target_hash: hash,
                license: "CC0-1.0".to_owned(),
            },
            binding: Default::default(),
            translation_fits: Vec::new(),
        };
        assert_eq!(pack.validate(), Ok(()));
        for name in [
            "mixamorig:Hips",
            "joint.part",
            "joint/path",
            "joint[0]",
            "手の骨",
        ] {
            pack.rig.joints[0].id = name.to_owned();
            pack.rig.root_joint_id = name.to_owned();
            pack.rig.structural_root_ids = vec![name.to_owned()];
            assert_eq!(pack.rig.validate(), Ok(()));
        }
        for invalid in ["", " "] {
            pack.rig.joints[0].id = invalid.to_owned();
            pack.rig.root_joint_id = invalid.to_owned();
            assert_eq!(
                pack.rig.validate(),
                Err(AnimationRigSignatureError::Invalid)
            );
        }
    }

    #[test]
    fn exact_held_sample_requires_a_named_finite_unit_time() {
        let valid = AnimatedMeshPlaybackCommand::Sample {
            clip: "idle".to_owned(),
            normalized_time: 0.0,
        };
        assert_eq!(valid.validate(), Ok(()));
        assert_eq!(
            AnimatedMeshPlaybackCommand::Sample {
                clip: "idle".to_owned(),
                normalized_time: 1.0,
            }
            .validate(),
            Ok(())
        );
        for normalized_time in [f32::NAN, f32::INFINITY, -0.01, 1.01] {
            assert_eq!(
                AnimatedMeshPlaybackCommand::Sample {
                    clip: "idle".to_owned(),
                    normalized_time,
                }
                .validate(),
                Err(AnimatedMeshPlaybackError::InvalidNormalizedTime)
            );
        }
        assert_eq!(
            AnimatedMeshPlaybackCommand::Sample {
                clip: "  ".to_owned(),
                normalized_time: 0.5,
            }
            .validate(),
            Err(AnimatedMeshPlaybackError::EmptyClip)
        );
    }

    #[test]
    fn play_start_point_is_a_finite_fraction_carried_through_pause_and_reconstruction() {
        let play = |start_normalized_time, restart| AnimatedMeshPlaybackCommand::Play {
            clip: "run".to_owned(),
            r#loop: AnimationLoopMode::Repeat,
            speed: 1.0,
            weight: 1.0,
            restart,
            fade_seconds: None,
            start_offset_seconds: None,
            start_normalized_time,
            start_paused: false,
        };
        for start in [f32::NAN, f32::INFINITY, -0.01] {
            assert_eq!(
                play(start, true).validate(),
                Err(AnimatedMeshPlaybackError::InvalidNormalizedTime)
            );
        }
        assert_eq!(play(1.37, true).validate(), Ok(()));

        let mut timeline = AnimatedMeshPlaybackTimeline::default();
        timeline.apply_command(&play(0.37, true), 1.0).unwrap();
        // Played again without a restart, the clip continues.
        timeline.apply_command(&play(0.9, false), 2.0).unwrap();
        timeline
            .apply_command(&AnimatedMeshPlaybackCommand::Pause, 3.0)
            .unwrap();
        let paused = timeline.snapshot_command(9.0).unwrap().unwrap();
        assert!(matches!(
            paused,
            AnimatedMeshPlaybackCommand::Play {
                start_offset_seconds: Some(offset),
                start_normalized_time,
                start_paused: true,
                ..
            } if (offset - 2.0).abs() < f64::EPSILON && start_normalized_time == 0.37
        ));
        let mut rebuilt = AnimatedMeshPlaybackTimeline::default();
        rebuilt.apply_command(&paused, 9.0).unwrap();
        assert_eq!(rebuilt, timeline);
    }

    #[test]
    fn direct_playback_timeline_reconstructs_current_offset_and_pause_without_history() {
        let play = AnimatedMeshPlaybackCommand::Play {
            clip: "run".to_owned(),
            r#loop: AnimationLoopMode::Repeat,
            speed: 1.5,
            weight: 0.75,
            restart: true,
            fade_seconds: Some(0.25),
            start_offset_seconds: None,
            start_normalized_time: 0.0,
            start_paused: false,
        };
        let mut timeline = AnimatedMeshPlaybackTimeline::default();
        timeline.apply_command(&play, 10.0).unwrap();
        let running = timeline.snapshot_command(12.0).unwrap().unwrap();
        assert!(matches!(
            running,
            AnimatedMeshPlaybackCommand::Play {
                restart: true,
                fade_seconds: None,
                start_offset_seconds: Some(offset),
                start_paused: false,
                ..
            } if (offset - 3.0).abs() < f64::EPSILON
        ));

        timeline
            .apply_command(&AnimatedMeshPlaybackCommand::Pause, 12.0)
            .unwrap();
        let paused = timeline.snapshot_command(99.0).unwrap().unwrap();
        assert!(matches!(
            paused,
            AnimatedMeshPlaybackCommand::Play {
                start_offset_seconds: Some(offset),
                start_paused: true,
                ..
            } if (offset - 3.0).abs() < f64::EPSILON
        ));

        timeline
            .apply_command(&AnimatedMeshPlaybackCommand::Resume, 100.0)
            .unwrap();
        let resumed = timeline.snapshot_command(102.0).unwrap().unwrap();
        assert!(matches!(
            resumed,
            AnimatedMeshPlaybackCommand::Play {
                start_offset_seconds: Some(offset),
                start_paused: false,
                ..
            } if (offset - 6.0).abs() < f64::EPSILON
        ));
    }
}
