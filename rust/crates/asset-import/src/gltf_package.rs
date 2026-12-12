use std::borrow::Cow;
use std::collections::BTreeMap;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use gltf::{buffer::Source as BufferSource, image::Source as ImageSource};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use voxel_convert::ParsedGltf;

use crate::{ImportCode, ImportDiagnostic};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GltfResource<'a> {
    /// Canonical project-relative URI, without a scheme, query, or fragment.
    pub uri: String,
    pub bytes: Cow<'a, [u8]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GltfSourceClosure {
    pub root_json: Vec<u8>,
    pub resources: Vec<GltfResource<'static>>,
}

/// A binary GLB and its relative resources, borrowed from their owner.
#[derive(Debug, Clone)]
pub struct GlbSourceClosure<'r, 'a> {
    pub root: &'r ParsedGlb<'a>,
    pub resources: Vec<GltfResource<'a>>,
    pub uris: ResourceUris,
}

/// How a closure's resource URIs are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceUris {
    /// The tool importer's rules: a URI must be a canonical relative path
    /// inside the project, and the closure must hold every resource.
    Canonical,
    /// A running product's trusted content. A URI is taken as written,
    /// percent-decoded where it decodes, and looked up by its owner. An
    /// image the closure does not hold stays a URI in the packed GLB, so the
    /// renderer draws its fallback; a missing buffer still refuses, as there
    /// is no geometry to read without it. A buffer's file is packed as it
    /// is, padded with zeros up to a `byteLength` it falls short of.
    AsWritten,
}

impl ResourceUris {
    fn resolve(self, uri: &str, path: &str) -> Result<String, ImportDiagnostic> {
        match self {
            Self::Canonical => canonical_resource_uri(uri, path),
            Self::AsWritten => Ok(percent_decode(uri).unwrap_or_else(|| uri.to_owned())),
        }
    }
}

/// A binary GLB root decoded once: its bytes and document, with the BIN
/// chunk borrowed from the bytes. Closure admission and the animated import
/// share it.
#[derive(Debug, Clone)]
pub struct ParsedGlb<'a> {
    bytes: &'a [u8],
    pub(crate) gltf: voxel_convert::ParsedGltf<'a>,
}

impl<'a> ParsedGlb<'a> {
    /// Decodes a binary GLB root that embeds a BIN chunk and requires only
    /// admitted extensions.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, ImportDiagnostic> {
        Ok(Self {
            bytes,
            gltf: parse_glb_root(bytes)?,
        })
    }

    /// Decodes runtime content, which is trusted, or a GLB the Engine wrote
    /// itself, such as a character body, without the checks [`Self::parse`]
    /// makes: only what decoding itself refuses is refused.
    pub fn decode(bytes: &'a [u8]) -> Result<Self, ImportDiagnostic> {
        let gltf = voxel_convert::decode_glb_document(bytes).map_err(|failure| {
            error(
                ImportCode::InvalidContainer,
                "source",
                format!("undecodable binary glTF 2.0 source: {failure}"),
                "write a binary glTF 2.0 document",
            )
        })?;
        Ok(Self { bytes, gltf })
    }

    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// The canonical relative resources the root references. Its embedded
    /// BIN chunk remains part of the root and is not returned here.
    pub fn relative_resource_uris(
        &self,
        uris: ResourceUris,
    ) -> Result<Vec<String>, ImportDiagnostic> {
        relative_resource_uris(&self.gltf, uris)
    }

    /// The external images, as written and percent-decoded, whose kind
    /// nothing declares: no `mimeType` and no `.png`, `.jpg` or `.jpeg`
    /// extension. A running product's closure (`ResourceUris::AsWritten`)
    /// leaves them as URIs, so they draw the renderer's fallback as a
    /// missing image does, for the owner to report.
    pub fn undeclared_images(&self) -> Vec<String> {
        self.gltf
            .document
            .images()
            .filter_map(|image| match image.source() {
                ImageSource::Uri {
                    uri,
                    mime_type: None,
                } if !uri.starts_with("data:") => {
                    let written = percent_decode(uri).unwrap_or_else(|| uri.to_owned());
                    image_mime(&written).is_none().then_some(written)
                }
                _ => None,
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedGltfSource {
    pub glb_bytes: Vec<u8>,
    /// SHA-256 over the root bytes and sorted canonical external resources.
    pub source_hash: String,
    pub source_byte_count: u64,
    pub external_resource_uris: Vec<String>,
}

/// Returns the canonical relative resources a filesystem-owning adapter must load.
/// Data URIs stay inside the root document and are deliberately omitted.
pub fn gltf_relative_resource_uris(root_json: &[u8]) -> Result<Vec<String>, ImportDiagnostic> {
    let parsed = parse_root(root_json)?;
    relative_resource_uris(&parsed, ResourceUris::Canonical)
}

fn relative_resource_uris(
    parsed: &ParsedGltf<'_>,
    uris: ResourceUris,
) -> Result<Vec<String>, ImportDiagnostic> {
    let mut authored_by_canonical = BTreeMap::<String, String>::new();
    for (path, uri) in document_resource_uris(parsed) {
        if uri.starts_with("data:") {
            continue;
        }
        let canonical = uris.resolve(uri, &path)?;
        if let Some(previous) = authored_by_canonical.insert(canonical.clone(), uri.to_owned()) {
            if previous != uri && uris == ResourceUris::Canonical {
                return Err(error(
                    ImportCode::MalformedSource,
                    path,
                    format!(
                        "resource URI `{uri}` collides canonically with `{previous}` as `{canonical}`"
                    ),
                    "use one unambiguous relative URI spelling for each resource",
                ));
            }
        }
    }
    Ok(authored_by_canonical.into_keys().collect())
}

/// Validates a complete immutable glTF source closure and deterministically packs
/// it into the Engine's existing self-contained GLB runtime contract.
pub fn admit_gltf_source(source: &GltfSourceClosure) -> Result<PackedGltfSource, ImportDiagnostic> {
    let parsed = parse_root(&source.root_json)?;
    let expected_uris = relative_resource_uris(&parsed, ResourceUris::Canonical)?;
    let resources = validate_resources(&source.resources, ResourceUris::Canonical)?;
    let supplied_uris = resources.keys().cloned().collect::<Vec<_>>();
    if expected_uris != supplied_uris {
        let missing = expected_uris
            .iter()
            .find(|uri| !resources.contains_key(*uri));
        let extra = supplied_uris
            .iter()
            .find(|uri| !expected_uris.contains(uri));
        let (path, message) = if let Some(uri) = missing {
            (
                "source.resources",
                format!("referenced resource `{uri}` is missing"),
            )
        } else {
            (
                "source.resources",
                format!(
                    "resource `{}` is not referenced by the glTF document",
                    extra.expect("unequal sets have a difference")
                ),
            )
        };
        return Err(error(
            ImportCode::ExternalResource,
            path,
            message,
            "provide exactly the complete resource closure referenced by the root document",
        ));
    }

    let mut root: Value = serde_json::from_slice(&source.root_json).map_err(|failure| {
        error(
            ImportCode::InvalidContainer,
            "source",
            format!("invalid glTF JSON: {failure}"),
            "export a valid glTF 2.0 JSON document",
        )
    })?;
    let root_object = root.as_object_mut().ok_or_else(|| {
        error(
            ImportCode::InvalidContainer,
            "source",
            "glTF root must be a JSON object",
            "export a valid glTF 2.0 JSON document",
        )
    })?;

    let mut packed_bin = Vec::new();
    let mut buffer_offsets = Vec::new();
    for buffer in parsed.document.buffers() {
        align_four(&mut packed_bin);
        let bytes = match buffer.source() {
            BufferSource::Bin => {
                return Err(error(
                    ImportCode::InvalidContainer,
                    format!("source.buffers[{}]", buffer.index()),
                    "JSON glTF cannot refer to an embedded GLB BIN chunk",
                    "use a relative or data URI for each JSON glTF buffer",
                ));
            }
            BufferSource::Uri(uri) => resolve_uri_bytes(
                uri,
                &format!("source.buffers[{}].uri", buffer.index()),
                &resources,
                DataKind::Buffer,
                ResourceUris::Canonical,
            )?,
        };
        if bytes.len() != buffer.length() {
            return Err(error(
                ImportCode::InvalidContainer,
                format!("source.buffers[{}].byteLength", buffer.index()),
                format!(
                    "declared byteLength {} does not match resolved byte count {}",
                    buffer.length(),
                    bytes.len()
                ),
                "repair the buffer byteLength or referenced resource bytes",
            ));
        }
        buffer_offsets.push(packed_bin.len());
        packed_bin.extend_from_slice(&bytes);
    }

    rewrite_buffer_views(root_object, &buffer_offsets)?;
    embed_uri_images(
        root_object,
        &parsed,
        &resources,
        &mut packed_bin,
        ResourceUris::Canonical,
    )?;
    let packed_length = packed_bin.len();
    root_object.insert(
        "buffers".to_owned(),
        Value::Array(vec![Value::Object(Map::from_iter([(
            "byteLength".to_owned(),
            Value::from(packed_length as u64),
        )]))]),
    );

    let json = serde_json::to_vec(&root).map_err(|failure| {
        error(
            ImportCode::InvalidContainer,
            "source",
            format!("canonical glTF JSON could not be encoded: {failure}"),
            "repair the source document",
        )
    })?;
    let glb_bytes = encode_glb(json, packed_bin)?;
    let total = closure_byte_count(source)?;
    Ok(PackedGltfSource {
        glb_bytes,
        source_hash: closure_hash(&source.root_json, &resources),
        source_byte_count: total,
        external_resource_uris: expected_uris,
    })
}

/// Validates a complete immutable binary GLB closure and packs its embedded
/// BIN chunk plus any relative buffers/images into one self-contained
/// GLB for the ordinary renderer resource path. A root that is already
/// self-contained is returned as it is, borrowed, and its parse serves the
/// import. The warnings are what [`ResourceUris::AsWritten`] perceived and
/// went on past: a buffer shorter than its declared `byteLength`.
pub fn admit_glb_source<'a>(
    source: &GlbSourceClosure<'_, 'a>,
) -> Result<(Cow<'a, [u8]>, Vec<ImportDiagnostic>), ImportDiagnostic> {
    let parsed = &source.root.gltf;
    let uris = source.uris;
    let resources = validate_resources(&source.resources, uris)?;
    if uris == ResourceUris::Canonical {
        let expected_uris = relative_resource_uris(parsed, uris)?;
        require_exact_resources(&expected_uris, &resources)?;
    }

    // Preserve already packed sources exactly, but normalize embedded data URIs
    // through the same resource packer used for declared companions.
    if document_resource_uris(parsed).is_empty()
        && parsed.document.buffers().count() == 1
        && parsed
            .document
            .buffers()
            .all(|buffer| matches!(buffer.source(), BufferSource::Bin))
    {
        return Ok((Cow::Borrowed(source.root.bytes), Vec::new()));
    }

    let mut root = glb_json_document(source.root.bytes, "source")?;
    let root_object = root.as_object_mut().ok_or_else(|| {
        error(
            ImportCode::InvalidContainer,
            "source",
            "GLB JSON root must be an object",
            "export a valid binary glTF 2.0 document",
        )
    })?;

    let embedded = parsed.blob.as_deref().ok_or_else(|| {
        error(
            ImportCode::InvalidContainer,
            "source",
            "binary GLB closure requires one embedded BIN chunk",
            "embed the primary buffer in the binary glTF root",
        )
    })?;
    let mut embedded_seen = false;
    let mut warnings = Vec::new();
    let mut packed_bin = Vec::new();
    let mut buffer_offsets = Vec::new();
    for buffer in parsed.document.buffers() {
        align_four(&mut packed_bin);
        let bytes = match buffer.source() {
            BufferSource::Bin if !embedded_seen => {
                embedded_seen = true;
                Cow::Borrowed(embedded)
            }
            BufferSource::Bin => {
                return Err(error(
                    ImportCode::InvalidContainer,
                    format!("source.buffers[{}]", buffer.index()),
                    "binary GLB closure has more than one embedded buffer",
                    "retain one embedded BIN buffer and use relative resources for any others",
                ));
            }
            // Without its buffer there is no geometry to read, so a missing
            // one refuses in either mode.
            BufferSource::Uri(uri) => resolve_uri_bytes(
                uri,
                &format!("source.buffers[{}].uri", buffer.index()),
                &resources,
                DataKind::Buffer,
                uris,
            )?,
        };
        let external = matches!(buffer.source(), BufferSource::Uri(_));
        if external && uris == ResourceUris::Canonical && bytes.len() != buffer.length() {
            return Err(error(
                ImportCode::InvalidContainer,
                format!("source.buffers[{}].byteLength", buffer.index()),
                format!(
                    "declared byteLength {} does not match resolved byte count {}",
                    buffer.length(),
                    bytes.len()
                ),
                "repair the buffer byteLength or referenced resource bytes",
            ));
        }
        buffer_offsets.push(packed_bin.len());
        packed_bin.extend_from_slice(&bytes);
        // Trusted content: a longer buffer is packed whole, which changes
        // nothing a view reads. A shorter one is padded with zeros to its
        // declared length, so every view still reads inside its own buffer,
        // never a neighbour's bytes or past the BIN.
        if external && bytes.len() < buffer.length() {
            packed_bin.resize(packed_bin.len() + buffer.length() - bytes.len(), 0);
            warnings.push(ImportDiagnostic::warning(
                ImportCode::InvalidContainer,
                format!("source.buffers[{}]", buffer.index()),
                format!(
                    "declares byteLength {} but its file holds {} bytes; the rest reads as zeros",
                    buffer.length(),
                    bytes.len()
                ),
                "write the whole buffer, or its byteLength",
            ));
        }
    }
    if !embedded_seen {
        return Err(error(
            ImportCode::InvalidContainer,
            "source.buffers",
            "binary GLB closure did not reference its embedded BIN chunk",
            "retain the primary embedded GLB buffer",
        ));
    }

    rewrite_buffer_views(root_object, &buffer_offsets)?;
    embed_uri_images(root_object, parsed, &resources, &mut packed_bin, uris)?;
    root_object.insert(
        "buffers".to_owned(),
        Value::Array(vec![Value::Object(Map::from_iter([(
            "byteLength".to_owned(),
            Value::from(packed_bin.len() as u64),
        )]))]),
    );
    let json = serde_json::to_vec(&root).map_err(|failure| {
        error(
            ImportCode::InvalidContainer,
            "source",
            format!("canonical GLB JSON could not be encoded: {failure}"),
            "repair the source document",
        )
    })?;
    Ok((Cow::Owned(encode_glb(json, packed_bin)?), warnings))
}

fn require_exact_resources(
    expected_uris: &[String],
    resources: &BTreeMap<String, &[u8]>,
) -> Result<(), ImportDiagnostic> {
    let supplied_uris = resources.keys().cloned().collect::<Vec<_>>();
    if expected_uris == supplied_uris {
        return Ok(());
    }
    let missing = expected_uris
        .iter()
        .find(|uri| !resources.contains_key(*uri));
    let extra = supplied_uris
        .iter()
        .find(|uri| !expected_uris.contains(uri));
    let message = if let Some(uri) = missing {
        format!("referenced resource `{uri}` is missing")
    } else {
        format!(
            "resource `{}` is not referenced by the glTF document",
            extra.expect("unequal sets have a difference")
        )
    };
    Err(error(
        ImportCode::ExternalResource,
        "source.resources",
        message,
        "provide exactly the complete resource closure referenced by the root document",
    ))
}

fn parse_root(root_json: &[u8]) -> Result<ParsedGltf<'_>, ImportDiagnostic> {
    let parsed = voxel_convert::parse_gltf_document(root_json).map_err(|failure| {
        error(
            ImportCode::InvalidContainer,
            "source",
            format!("invalid glTF 2.0 JSON source: {failure}"),
            "export a valid glTF 2.0 JSON document",
        )
    })?;
    if parsed.blob.is_some() {
        return Err(error(
            ImportCode::InvalidContainer,
            "source",
            "glTF source closure root must be JSON rather than a GLB container",
            "send .glb sources through the existing binary import path",
        ));
    }
    validate_required_extensions(&parsed)?;
    Ok(parsed)
}

fn parse_glb_root(root_glb: &[u8]) -> Result<ParsedGltf<'_>, ImportDiagnostic> {
    if root_glb.len() >= 12 && &root_glb[..4] == b"glTF" {
        let declared_length =
            u32::from_le_bytes(root_glb[8..12].try_into().expect("fixed GLB header slice"))
                as usize;
        if declared_length != root_glb.len() {
            return Err(error(
                ImportCode::InvalidContainer,
                "source",
                "GLB header declared length does not match input byte count",
                "export a valid binary glTF 2.0 file",
            ));
        }
    }
    let parsed = voxel_convert::parse_gltf_document(root_glb).map_err(|failure| {
        error(
            ImportCode::InvalidContainer,
            "source",
            format!("invalid binary glTF 2.0 source: {failure}"),
            "export a valid binary glTF 2.0 document",
        )
    })?;
    if parsed.blob.is_none() {
        return Err(error(
            ImportCode::InvalidContainer,
            "source",
            "binary GLB closure root must contain an embedded BIN chunk",
            "send JSON glTF sources through the existing JSON closure path",
        ));
    }
    validate_required_extensions(&parsed)?;
    Ok(parsed)
}

/// Closure packing and animated admission share the renderer capability set.
/// Parser features alone do not admit an unsupported required extension.
fn validate_required_extensions(parsed: &ParsedGltf<'_>) -> Result<(), ImportDiagnostic> {
    for extension in parsed.document.extensions_required() {
        if !crate::animated_glb::is_admitted_extension(extension) {
            return Err(error(
                ImportCode::UnsupportedFeature,
                "source.extensionsRequired",
                format!("required glTF extension `{extension}` is not admitted"),
                "export core glTF data or an admitted required extension",
            ));
        }
    }
    Ok(())
}

fn document_resource_uris<'p>(parsed: &'p ParsedGltf<'_>) -> Vec<(String, &'p str)> {
    let mut uris = Vec::new();
    for buffer in parsed.document.buffers() {
        if let BufferSource::Uri(uri) = buffer.source() {
            uris.push((format!("source.buffers[{}].uri", buffer.index()), uri));
        }
    }
    for image in parsed.document.images() {
        if let ImageSource::Uri { uri, .. } = image.source() {
            uris.push((format!("source.images[{}].uri", image.index()), uri));
        }
    }
    uris
}

fn validate_resources<'a>(
    resources: &'a [GltfResource<'_>],
    uris: ResourceUris,
) -> Result<BTreeMap<String, &'a [u8]>, ImportDiagnostic> {
    let mut result = BTreeMap::new();
    for (index, resource) in resources.iter().enumerate() {
        if uris == ResourceUris::AsWritten {
            // The owner looked each one up by the URI it was given.
            result.insert(resource.uri.clone(), resource.bytes.as_ref());
            continue;
        }
        let canonical =
            canonical_resource_uri(&resource.uri, &format!("source.resources[{index}].uri"))?;
        if canonical != resource.uri {
            return Err(error(
                ImportCode::MalformedSource,
                format!("source.resources[{index}].uri"),
                format!("resource URI must be canonical `{canonical}`"),
                "pass canonical project-relative resource identities",
            ));
        }
        if resource.bytes.is_empty() {
            return Err(error(
                ImportCode::MalformedSource,
                format!("source.resources[{index}].bytes"),
                "external resource is empty",
                "provide the referenced buffer or image bytes",
            ));
        }
        if result
            .insert(canonical.clone(), resource.bytes.as_ref())
            .is_some()
        {
            return Err(error(
                ImportCode::MalformedSource,
                format!("source.resources[{index}].uri"),
                format!("duplicate resource URI `{canonical}`"),
                "provide each canonical resource exactly once",
            ));
        }
    }
    Ok(result)
}

fn canonical_resource_uri(uri: &str, path: &str) -> Result<String, ImportDiagnostic> {
    if uri.is_empty()
        || uri.trim() != uri
        || uri.starts_with('/')
        || uri.starts_with('\\')
        || uri.contains('\\')
        || uri.contains('?')
        || uri.contains('#')
        || uri.contains('\0')
    {
        return Err(external_uri(path, uri));
    }
    let decoded = percent_decode(uri).ok_or_else(|| {
        error(
            ImportCode::MalformedSource,
            path,
            format!("resource URI `{uri}` contains invalid percent encoding or UTF-8"),
            "use a valid UTF-8 project-relative URI",
        )
    })?;
    if decoded.starts_with('/')
        || decoded.starts_with('\\')
        || decoded.contains('\\')
        || decoded.contains('?')
        || decoded.contains('#')
        || decoded.contains(':')
        || decoded
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(external_uri(path, uri));
    }
    Ok(decoded)
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex(bytes.get(index + 1).copied()?)?;
            let low = hex(bytes.get(index + 2).copied()?)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

fn hex(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum DataKind {
    Buffer,
    Image,
}

fn resolve_uri_bytes<'a>(
    uri: &str,
    path: &str,
    resources: &BTreeMap<String, &'a [u8]>,
    kind: DataKind,
    uris: ResourceUris,
) -> Result<Cow<'a, [u8]>, ImportDiagnostic> {
    if uri.starts_with("data:") {
        return decode_data_uri(uri, path, kind).map(|(_, bytes)| Cow::Owned(bytes));
    }
    let canonical = uris.resolve(uri, path)?;
    resources
        .get(&canonical)
        .map(|bytes| Cow::Borrowed(*bytes))
        .ok_or_else(|| {
            error(
                ImportCode::ExternalResource,
                path,
                format!("referenced resource `{canonical}` is missing"),
                "provide the complete immutable glTF resource closure",
            )
        })
}

fn decode_data_uri(
    uri: &str,
    path: &str,
    kind: DataKind,
) -> Result<(String, Vec<u8>), ImportDiagnostic> {
    let (metadata, encoded) = uri
        .strip_prefix("data:")
        .and_then(|value| value.split_once(','))
        .ok_or_else(|| malformed_data_uri(path))?;
    let mime = metadata
        .strip_suffix(";base64")
        .ok_or_else(|| malformed_data_uri(path))?;
    let allowed = match kind {
        DataKind::Buffer => matches!(mime, "application/octet-stream" | "application/gltf-buffer"),
        DataKind::Image => matches!(mime, "image/png" | "image/jpeg"),
    };
    if !allowed {
        return Err(error(
            ImportCode::UnsupportedFeature,
            path,
            format!("data URI MIME type `{mime}` is not admitted"),
            "use base64 application/octet-stream buffers or PNG/JPEG images",
        ));
    }
    let bytes = BASE64
        .decode(encoded)
        .map_err(|_| malformed_data_uri(path))?;
    if bytes.is_empty() {
        return Err(error(
            ImportCode::MalformedSource,
            path,
            "decoded data URI is empty",
            "provide the referenced buffer or image bytes",
        ));
    }
    Ok((mime.to_owned(), bytes))
}

fn rewrite_buffer_views(
    root: &mut Map<String, Value>,
    buffer_offsets: &[usize],
) -> Result<(), ImportDiagnostic> {
    let Some(views) = root.get_mut("bufferViews").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for (index, view) in views.iter_mut().enumerate() {
        let object = view.as_object_mut().ok_or_else(|| invalid_view(index))?;
        let buffer = object
            .get("buffer")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .filter(|value| *value < buffer_offsets.len())
            .ok_or_else(|| invalid_view(index))?;
        let local = object
            .get("byteOffset")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let offset = u64::try_from(buffer_offsets[buffer])
            .ok()
            .and_then(|base| base.checked_add(local))
            .ok_or_else(|| resource_limit("source.bufferViews", "packed offset overflowed"))?;
        object.insert("buffer".to_owned(), Value::from(0));
        object.insert("byteOffset".to_owned(), Value::from(offset));
    }
    Ok(())
}

fn embed_uri_images(
    root: &mut Map<String, Value>,
    parsed: &ParsedGltf<'_>,
    resources: &BTreeMap<String, &[u8]>,
    packed_bin: &mut Vec<u8>,
    uris: ResourceUris,
) -> Result<(), ImportDiagnostic> {
    for image in parsed.document.images() {
        let ImageSource::Uri { uri, mime_type } = image.source() else {
            continue;
        };
        let path = format!("source.images[{}].uri", image.index());
        let (resolved_mime, bytes) = if uri.starts_with("data:") {
            let (mime, bytes) = decode_data_uri(uri, &path, DataKind::Image)?;
            (mime, Cow::Owned(bytes))
        } else {
            let canonical = uris.resolve(uri, &path)?;
            let declared = mime_type.or_else(|| image_mime(&canonical));
            if uris == ResourceUris::AsWritten
                && (declared.is_none() || !resources.contains_key(&canonical))
            {
                // Left as a URI, an image the closure does not hold, or one
                // whose kind nothing declares, decodes to nothing and the
                // renderer samples its white fallback; the owner warns
                // (`ParsedGlb::undeclared_images`).
                continue;
            }
            // The image's declared `mimeType` names its kind; a document that
            // declares none is read by the resource's extension.
            let declared = declared.ok_or_else(|| {
                error(
                    ImportCode::UnsupportedFeature,
                    path.clone(),
                    format!(
                        "image resource `{canonical}` declares no MIME type and is not PNG or JPEG"
                    ),
                    "declare the image's mimeType, or use a .png, .jpg, or .jpeg image resource",
                )
            })?;
            (
                declared.to_owned(),
                resources
                    .get(&canonical)
                    .map(|bytes| Cow::Borrowed(*bytes))
                    .ok_or_else(|| {
                        error(
                            ImportCode::ExternalResource,
                            path.clone(),
                            format!("referenced image `{canonical}` is missing"),
                            "provide the complete immutable glTF resource closure",
                        )
                    })?,
            )
        };
        align_four(packed_bin);
        let offset = packed_bin.len();
        packed_bin.extend_from_slice(&bytes);
        let view_index = root
            .get("bufferViews")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let view = Value::Object(Map::from_iter([
            ("buffer".to_owned(), Value::from(0)),
            ("byteOffset".to_owned(), Value::from(offset as u64)),
            ("byteLength".to_owned(), Value::from(bytes.len() as u64)),
        ]));
        root.entry("bufferViews".to_owned())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .expect("bufferViews created as array")
            .push(view);
        let object = root
            .get_mut("images")
            .and_then(Value::as_array_mut)
            .and_then(|images| images.get_mut(image.index()))
            .and_then(Value::as_object_mut)
            .ok_or_else(|| {
                error(
                    ImportCode::InvalidContainer,
                    format!("source.images[{}]", image.index()),
                    "image entry must be an object",
                    "repair the glTF image entry",
                )
            })?;
        object.remove("uri");
        object.insert("bufferView".to_owned(), Value::from(view_index as u64));
        object.insert("mimeType".to_owned(), Value::from(resolved_mime));
    }
    Ok(())
}

fn image_mime(uri: &str) -> Option<&'static str> {
    let extension = uri.rsplit_once('.')?.1;
    if extension.eq_ignore_ascii_case("png") {
        Some("image/png")
    } else if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        Some("image/jpeg")
    } else {
        None
    }
}

fn encode_glb(mut json: Vec<u8>, mut bin: Vec<u8>) -> Result<Vec<u8>, ImportDiagnostic> {
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12usize
        .checked_add(8 + json.len())
        .and_then(|value| value.checked_add(8 + bin.len()))
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| resource_limit("source", "packed GLB length exceeds u32"))?;
    let mut output = Vec::with_capacity(total as usize);
    output.extend_from_slice(b"glTF");
    output.extend_from_slice(&2u32.to_le_bytes());
    output.extend_from_slice(&total.to_le_bytes());
    output.extend_from_slice(&(json.len() as u32).to_le_bytes());
    output.extend_from_slice(&0x4e4f_534au32.to_le_bytes());
    output.extend_from_slice(&json);
    output.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    output.extend_from_slice(&0x004e_4942u32.to_le_bytes());
    output.extend_from_slice(&bin);
    Ok(output)
}

fn closure_hash(root: &[u8], resources: &BTreeMap<String, &[u8]>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"rusty-engine.gltf-source-closure.v1\0");
    hash_field(&mut hasher, b"root", root);
    for (uri, bytes) in resources {
        hash_field(&mut hasher, uri.as_bytes(), bytes);
    }
    format!("{:x}", hasher.finalize())
}

fn hash_field(hasher: &mut Sha256, name: &[u8], bytes: &[u8]) {
    hasher.update((name.len() as u64).to_le_bytes());
    hasher.update(name);
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

fn closure_byte_count(source: &GltfSourceClosure) -> Result<u64, ImportDiagnostic> {
    source
        .resources
        .iter()
        .try_fold(source.root_json.len() as u64, |total, resource| {
            total
                .checked_add(resource.bytes.len() as u64)
                .ok_or_else(|| {
                    resource_limit("source.resources", "source closure byte count overflowed")
                })
        })
}

/// The raw JSON chunk of a GLB its caller has already decoded (the `gltf`
/// crate checked its header, version and chunks), so only the chunk's
/// bounds are read here, to slice it.
pub(crate) fn glb_json_document(source: &[u8], locus: &str) -> Result<Value, ImportDiagnostic> {
    const JSON_CHUNK_START: usize = 20;
    let json_end = source
        .get(12..16)
        .map(|length| u32::from_le_bytes(length.try_into().expect("four bytes")) as usize)
        .and_then(|length| JSON_CHUNK_START.checked_add(length))
        .filter(|end| *end <= source.len())
        .ok_or_else(|| {
            error(
                ImportCode::InvalidContainer,
                locus,
                "GLB JSON chunk lies outside the source",
                "export a valid binary glTF 2.0 file",
            )
        })?;
    serde_json::from_slice(&source[JSON_CHUNK_START..json_end]).map_err(|failure| {
        error(
            ImportCode::InvalidContainer,
            locus,
            format!("GLB JSON chunk is invalid: {failure}"),
            "repair the embedded glTF JSON document",
        )
    })
}

fn align_four(bytes: &mut Vec<u8>) {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
}

fn invalid_view(index: usize) -> ImportDiagnostic {
    error(
        ImportCode::InvalidContainer,
        format!("source.bufferViews[{index}]"),
        "buffer view has an invalid buffer reference",
        "repair the glTF buffer view",
    )
}

fn malformed_data_uri(path: &str) -> ImportDiagnostic {
    error(
        ImportCode::MalformedSource,
        path,
        "data URI must contain a supported MIME type and valid base64 payload",
        "use a valid base64 data URI",
    )
}

fn external_uri(path: &str, uri: &str) -> ImportDiagnostic {
    error(
        ImportCode::ExternalResource,
        path,
        format!("resource URI `{uri}` is not a safe project-relative path"),
        "remove network, absolute, traversal, query, fragment, and backslash paths",
    )
}

fn resource_limit(path: &str, message: &str) -> ImportDiagnostic {
    error(
        ImportCode::ResourceLimit,
        path,
        message,
        "keep the packed GLB and offsets within their format representation",
    )
}

fn error(
    code: ImportCode,
    path: impl Into<String>,
    message: impl Into<String>,
    remedy: impl Into<String>,
) -> ImportDiagnostic {
    ImportDiagnostic::error(code, path, message, remedy)
}
