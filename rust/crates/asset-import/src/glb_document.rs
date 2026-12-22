//! Decoding a glTF document, for the tools and for runtime admission.

use std::borrow::Cow;

/// A decoded glTF document and, for a GLB, its BIN chunk borrowed from the
/// source bytes.
#[derive(Debug, Clone)]
pub(crate) struct ParsedGltf<'a> {
    pub(crate) document: gltf::Document,
    pub(crate) blob: Option<Cow<'a, [u8]>>,
}

/// Decodes a GLB and validates its document against glTF's schema. Required
/// extensions are left to the caller, which knows the ones the Engine reads:
/// gltf-json's own list omits some of those it implements.
pub(crate) fn parse_glb_document(source: &[u8]) -> Result<ParsedGltf<'_>, gltf::Error> {
    use gltf::json::validation::{Error, Validate};
    let parsed = decode_glb_document(source)?;
    let root = parsed.document.as_json();
    let mut errors = Vec::new();
    root.validate(root, gltf::json::Path::new, &mut |path, error| {
        let path = path();
        if error != Error::Unsupported || !path.as_str().starts_with("extensionsRequired") {
            errors.push((path, error));
        }
    });
    if errors.is_empty() {
        Ok(parsed)
    } else {
        Err(gltf::Error::Validation(errors))
    }
}

/// Decodes a binary GLB document without validating it: runtime content is
/// trusted, and the host admits GLBs only, declared by their `.glb`
/// extension or the API that takes them.
pub(crate) fn decode_glb_document(source: &[u8]) -> Result<ParsedGltf<'_>, gltf::Error> {
    let glb = gltf::binary::Glb::from_slice(source)?;
    Ok(ParsedGltf {
        document: gltf::Document::from_json_without_validation(gltf::json::Root::from_slice(
            &glb.json,
        )?),
        blob: glb.bin,
    })
}
