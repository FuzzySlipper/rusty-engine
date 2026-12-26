//! The voxel-volume content format: one JSON artifact of sparse runs, their
//! materials and where they came from. Content is trusted: it is decoded as
//! written, with the identities it states, and nothing here checks or hashes
//! it. [`cube_object`] is another format, of furniture.

#![forbid(unsafe_code)]

pub mod cube_object;

use serde::{Deserialize, Serialize};

pub const VOXEL_ASSET_SCHEMA_VERSION: u32 = 1;

/// One complete voxel-volume artifact carrying its own identities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoxelAsset {
    pub schema_version: u32,
    pub asset_id: String,
    pub grid: VoxelAssetGrid,
    pub bounds: VoxelAssetBounds,
    pub representation: VoxelRepresentation,
    /// Which catalog material each slot means.
    pub material_palette: Vec<VoxelAssetMaterialBinding>,
    pub material_map: Vec<VoxelAssetMaterialMapping>,
    pub provenance: VoxelAssetProvenance,
    /// The identity its writer gave its sparse occupancy alone.
    pub voxel_data_hash: String,
    /// The identity its writer gave the whole asset.
    pub content_hash: String,
}

/// Local voxel coordinates become engine addresses by adding `origin`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoxelAssetGrid {
    pub coordinate_system: VoxelCoordinateSystem,
    pub cell_size: f64,
    pub chunk_size: u32,
    pub origin: [i64; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VoxelCoordinateSystem {
    RightHandedYUp,
}

/// Inclusive bounds in the asset's local voxel coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoxelAssetBounds {
    pub min: [i64; 3],
    pub max: [i64; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoxelRepresentation {
    pub kind: VoxelRepresentationKind,
    pub sparse_runs: Vec<VoxelSparseRun>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VoxelRepresentationKind {
    SparseRuns,
}

/// A run of solid cells along +X. Omitted cells are empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoxelSparseRun {
    pub start: [i64; 3],
    pub length: u32,
    pub material_slot: u16,
}

/// The explicit source-to-runtime material choice its writer made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoxelAssetMaterialMapping {
    pub source_material_slot: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_material_name: Option<String>,
    pub voxel_material_slot: u16,
}

/// One durable voxel-slot binding to a material asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoxelAssetMaterialBinding {
    pub material_slot: u16,
    pub material_asset_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoxelAssetProvenance {
    pub kind: VoxelAssetProvenanceKind,
    pub source_path: String,
    pub source_sha256: String,
    pub source_byte_count: u64,
    pub converter: String,
    pub settings_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VoxelAssetProvenanceKind {
    /// A bounded authoring volume initialized and edited through a named host
    /// operation rather than derived from an imported mesh.
    Authored,
    ConvertedStaticMesh,
    /// Deterministic cells produced by a named, versioned environment generator.
    GeneratedEnvironment,
}

/// One solid cell and its material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxelCell {
    pub coordinate: [i64; 3],
    pub material_slot: u16,
}

/// Decodes a voxel asset as written. An error names the field it is at.
pub fn decode_voxel_asset(input: &str) -> Result<VoxelAsset, String> {
    let mut deserializer = serde_json::Deserializer::from_str(input);
    serde_path_to_error::deserialize(&mut deserializer)
        .map_err(|error| format!("{}: {}", error.path(), error.inner()))
}

impl VoxelAsset {
    /// The solid cells its runs hold.
    pub fn voxel_count(&self) -> usize {
        self.representation
            .sparse_runs
            .iter()
            .map(|run| run.length as usize)
            .sum()
    }

    /// Its cells at engine addresses: local coordinates plus the origin.
    pub fn cells(&self) -> Vec<VoxelCell> {
        let origin = self.grid.origin;
        let mut cells = Vec::with_capacity(self.voxel_count());
        for run in &self.representation.sparse_runs {
            for offset in 0..run.length {
                cells.push(VoxelCell {
                    coordinate: [
                        origin[0] + run.start[0] + i64::from(offset),
                        origin[1] + run.start[1],
                        origin[2] + run.start[2],
                    ],
                    material_slot: run.material_slot,
                });
            }
        }
        cells
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WALL: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../content/assets/kenney-wall-a.voxel.json"
    ));

    #[test]
    fn an_asset_decodes_and_its_cells_are_placed_at_its_origin() {
        let mut asset = decode_voxel_asset(WALL).unwrap();
        let cells = asset.cells();
        assert!(!cells.is_empty());
        assert_eq!(cells.len(), asset.voxel_count());
        asset.grid.origin = asset.grid.origin.map(|axis| axis + 5);
        let moved = asset.cells();
        assert_eq!(
            moved[0].coordinate,
            cells[0].coordinate.map(|axis| axis + 5)
        );
    }

    #[test]
    fn a_field_the_format_does_not_have_is_named() {
        let error =
            decode_voxel_asset(&WALL.replacen("\"cellSize\"", "\"cellsize\"", 1)).unwrap_err();
        assert!(error.contains("cellsize"), "{error}");
    }
}
