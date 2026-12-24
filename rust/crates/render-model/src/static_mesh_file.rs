//! A binary static mesh file, `.rstatmsh`: the static mesh JSON document,
//! with its payload read from the packed mesh resource that follows it.

use crate::{
    decode_mesh_resource_payload, pack_named_mesh_resources, StaticMeshAsset,
    MAX_MESH_RESOURCE_BYTES,
};

/// The extension that declares the form.
pub const STATIC_MESH_EXTENSION: &str = ".rstatmsh";
/// Written for tools to know the file by, and not read.
const MAGIC: [u8; 8] = *b"RSTATMSH";
const HEADER_BYTES: usize = MAGIC.len() + 4;

/// `mesh`, whose streams are inline, as such a file.
pub fn write_static_mesh(mesh: &StaticMeshAsset) -> Result<Vec<u8>, String> {
    // A reader names the resource by the file it came in.
    let mut packed = pack_named_mesh_resources(
        std::slice::from_ref(&mesh.payload),
        MAX_MESH_RESOURCE_BYTES,
        |_| "static-mesh-file".to_owned(),
    )
    .map_err(|error| format!("{error:?}"))?;
    let (Some(payload), Some(resource)) = (packed.payloads.pop(), packed.resources.pop()) else {
        return Err("the mesh packed to no resource".to_owned());
    };
    let document = serde_json::to_vec(&StaticMeshAsset {
        payload,
        ..mesh.clone()
    })
    .map_err(|error| error.to_string())?;
    let length = u32::try_from(document.len()).map_err(|error| error.to_string())?;
    let mut file = Vec::with_capacity(HEADER_BYTES + document.len() + resource.bytes.len());
    file.extend(MAGIC);
    file.extend(length.to_le_bytes());
    file.extend(document);
    file.extend(resource.bytes);
    Ok(file)
}

/// The document of such a file, whose payload names the resource, and where
/// in the file that resource begins.
pub fn read_static_mesh(file: &[u8]) -> Result<(StaticMeshAsset, usize), String> {
    let length = file
        .get(MAGIC.len()..HEADER_BYTES)
        .and_then(|length| length.try_into().ok())
        .map(|length| u32::from_le_bytes(length) as usize)
        .ok_or("binary static mesh is truncated")?;
    let resource = HEADER_BYTES.saturating_add(length);
    let document = file
        .get(HEADER_BYTES..resource)
        .ok_or("binary static mesh descriptor is truncated")?;
    let mesh = serde_json::from_slice(document).map_err(|error| error.to_string())?;
    Ok((mesh, resource))
}

/// The mesh of such a file with its streams inline, for tools that change
/// it.
pub fn read_inline_static_mesh(file: &[u8]) -> Result<StaticMeshAsset, String> {
    let (mut mesh, resource) = read_static_mesh(file)?;
    mesh.payload = decode_mesh_resource_payload(&mesh.payload, &file[resource..])
        .map_err(|error| format!("{error:?}"))?;
    Ok(mesh)
}
