use std::{collections::BTreeMap, sync::Arc};

use svc_mesh::{
    mesh_cells_standalone_with_options, MeshError, MeshVoxelCell, SurfaceMeshLimits,
    SurfaceMeshOptions,
};
use voxel_asset::{
    decode_trusted_voxel_object, resolve_voxel_frame, VoxelFrameCell, VoxelObjectAsset,
    VoxelObjectError, VoxelObjectFrameAnchor, VoxelObjectFrameCollision,
};

use crate::{
    AdmittedVoxelObject, VoxelObjectAdmissionOptions, VoxelObjectFrameSource,
    VoxelObjectRuntimeClip, VoxelObjectRuntimeFrame,
};

#[derive(Debug)]
pub enum VoxelObjectAdmissionError {
    Asset(VoxelObjectError),
    Mesh(MeshError),
    DurationOverflow { clip: String },
}

impl std::fmt::Display for VoxelObjectAdmissionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Asset(error) => error.fmt(formatter),
            Self::Mesh(error) => error.fmt(formatter),
            Self::DurationOverflow { clip } => {
                write!(
                    formatter,
                    "voxel object clip `{clip}` duration exceeds u64 microseconds"
                )
            }
        }
    }
}

impl std::error::Error for VoxelObjectAdmissionError {}

/// Admits a voxel object file. Runtime content is trusted: the file is
/// decoded with the identities it states, which the tools that wrote it
/// computed and checked (`decode_voxel_object` verifies them).
pub fn admit_voxel_object_json(
    input: &str,
) -> Result<AdmittedVoxelObject, VoxelObjectAdmissionError> {
    let object = decode_trusted_voxel_object(input).map_err(VoxelObjectAdmissionError::Asset)?;
    admit_voxel_object(object)
}

/// Admit an object as decoded or as `with_computed_voxel_object_hashes`
/// made it, meshing each distinct frame once.
pub fn admit_voxel_object(
    object: VoxelObjectAsset,
) -> Result<AdmittedVoxelObject, VoxelObjectAdmissionError> {
    admit_voxel_object_with_options(object, VoxelObjectAdmissionOptions::default())
}

pub fn admit_voxel_object_with_options(
    object: VoxelObjectAsset,
    options: VoxelObjectAdmissionOptions,
) -> Result<AdmittedVoxelObject, VoxelObjectAdmissionError> {
    let mut builder = AdmissionBuilder::new(&object, options);
    let default_cells = object.resolve_default_frame();
    builder.push_frame(
        VoxelObjectFrameSource::Default,
        object.default_frame.voxel_data_hash.clone(),
        default_cells,
        Vec::new(),
        None,
    )?;

    let mut clips = Vec::with_capacity(object.clips.len());
    for clip in &object.clips {
        let mut frame_indices = Vec::with_capacity(clip.frames.len());
        let mut frame_durations_micros = Vec::with_capacity(clip.frames.len());
        let default_duration = seconds_to_micros(1.0 / clip.frames_per_second);
        let mut duration_micros = 0_u64;
        for (frame_index, animation_frame) in clip.frames.iter().enumerate() {
            let cells = resolve_voxel_frame(&animation_frame.frame);
            let runtime_index = builder.push_frame(
                VoxelObjectFrameSource::Clip {
                    clip: clip.id.clone(),
                    frame: frame_index as u32,
                },
                animation_frame.frame.voxel_data_hash.clone(),
                cells,
                animation_frame.anchors.clone(),
                animation_frame.collision.clone(),
            )?;
            frame_indices.push(runtime_index);
            let frame_duration = animation_frame
                .duration_seconds
                .map(seconds_to_micros)
                .unwrap_or(default_duration);
            duration_micros = duration_micros.checked_add(frame_duration).ok_or_else(|| {
                VoxelObjectAdmissionError::DurationOverflow {
                    clip: clip.id.clone(),
                }
            })?;
            frame_durations_micros.push(frame_duration);
        }
        clips.push(VoxelObjectRuntimeClip {
            id: clip.id.clone(),
            name: clip.name.clone(),
            frame_indices,
            frame_durations_micros,
            duration_micros,
        });
    }

    let (frames, meshes) = builder.finish();
    Ok(AdmittedVoxelObject::new(
        object,
        frames,
        clips,
        meshes,
        options.surface_mode,
    ))
}

/// A voxel object is meshed without work caps: runtime content is trusted.
/// What bounds it is the mesh's representation, u32 vertex and index counts.
const SURFACE_MESH_REPRESENTATION: SurfaceMeshLimits = SurfaceMeshLimits {
    max_source_faces: u64::MAX,
    max_sampled_cells: u64::MAX,
    max_vertices: u32::MAX,
    max_indices: u32::MAX,
    max_temporary_field_bytes: u64::MAX,
    max_material_partitions: u32::MAX,
};

fn seconds_to_micros(seconds: f64) -> u64 {
    (seconds * 1_000_000.0).round().max(1.0) as u64
}

struct AdmissionBuilder<'a> {
    object: &'a VoxelObjectAsset,
    options: VoxelObjectAdmissionOptions,
    frames: Vec<VoxelObjectRuntimeFrame>,
    meshes: Vec<Arc<svc_mesh::MeshPayload>>,
    meshes_by_hash: BTreeMap<String, u32>,
}

impl<'a> AdmissionBuilder<'a> {
    fn new(object: &'a VoxelObjectAsset, options: VoxelObjectAdmissionOptions) -> Self {
        Self {
            object,
            options,
            frames: Vec::new(),
            meshes: Vec::new(),
            meshes_by_hash: BTreeMap::new(),
        }
    }

    fn push_frame(
        &mut self,
        source: VoxelObjectFrameSource,
        voxel_data_hash: String,
        cells: Vec<VoxelFrameCell>,
        anchors: Vec<VoxelObjectFrameAnchor>,
        collision: Option<VoxelObjectFrameCollision>,
    ) -> Result<u32, VoxelObjectAdmissionError> {
        let cells: Arc<[VoxelFrameCell]> = cells.into();
        let mesh_index = if let Some(index) = self.meshes_by_hash.get(&voxel_data_hash) {
            *index
        } else {
            let mesh_cells = cells
                .iter()
                .map(|cell| MeshVoxelCell {
                    coordinate: cell.coordinate,
                    material_slot: cell.material_slot,
                })
                .collect::<Vec<_>>();
            let mesh = mesh_cells_standalone_with_options(
                self.object.grid.cell_size,
                self.object.grid.pivot,
                &mesh_cells,
                SurfaceMeshOptions {
                    mode: self.options.surface_mode,
                    limits: SURFACE_MESH_REPRESENTATION,
                    ..SurfaceMeshOptions::default()
                },
            )
            .map_err(VoxelObjectAdmissionError::Mesh)?;
            let index = self.meshes.len() as u32;
            self.meshes.push(Arc::new(mesh));
            self.meshes_by_hash.insert(voxel_data_hash.clone(), index);
            index
        };

        let index = self.frames.len() as u32;
        self.frames.push(VoxelObjectRuntimeFrame {
            index,
            source,
            voxel_data_hash,
            cells,
            mesh_index,
            anchors: anchors.into(),
            collision,
        });
        Ok(index)
    }

    fn finish(
        self,
    ) -> (
        Vec<VoxelObjectRuntimeFrame>,
        Vec<Arc<svc_mesh::MeshPayload>>,
    ) {
        (self.frames, self.meshes)
    }
}
