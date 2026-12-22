use core_assets::{AssetHash, AssetId, AssetReference, AssetVersionReq};
use serde::{de::Error, Deserialize, Deserializer};

use crate::{AssetCatalog, CatalogEntry, Rgba};

/// Why a catalog document did not decode, and the field it stopped at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogDecodeError {
    pub path: String,
    pub message: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    entries: Vec<CatalogEntry>,
}

/// A catalog from its authored JSON document.
pub fn decode_catalog(input: &str) -> Result<AssetCatalog, CatalogDecodeError> {
    let mut deserializer = serde_json::Deserializer::from_str(input);
    let document: Document =
        serde_path_to_error::deserialize(&mut deserializer).map_err(|error| {
            CatalogDecodeError {
                path: error.path().to_string(),
                message: error.inner().to_string(),
            }
        })?;
    Ok(AssetCatalog::from_entries(document.entries))
}

pub(crate) fn asset_id<'de, D: Deserializer<'de>>(input: D) -> Result<AssetId, D::Error> {
    AssetId::parse(&String::deserialize(input)?).map_err(D::Error::custom)
}

pub(crate) fn optional_hash<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<AssetHash>, D::Error> {
    Option::<String>::deserialize(input)?
        .map(|hash| AssetHash::parse(&hash).map_err(D::Error::custom))
        .transpose()
}

pub(crate) fn rgba<'de, D: Deserializer<'de>>(input: D) -> Result<Rgba, D::Error> {
    let [r, g, b, a] = <[f32; 4]>::deserialize(input)?;
    Ok(Rgba { r, g, b, a })
}

/// The document's form of an [`AssetReference`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    #[serde(deserialize_with = "asset_id")]
    id: AssetId,
    #[serde(default)]
    version: Version,
    #[serde(default, deserialize_with = "optional_hash")]
    hash: Option<AssetHash>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, tag = "req", rename_all = "camelCase")]
enum Version {
    #[default]
    Any,
    Exact {
        value: u32,
    },
    AtLeast {
        value: u32,
    },
}

impl From<Reference> for AssetReference {
    fn from(reference: Reference) -> Self {
        let version = match reference.version {
            Version::Any => AssetVersionReq::Any,
            Version::Exact { value } => AssetVersionReq::Exact(value),
            Version::AtLeast { value } => AssetVersionReq::AtLeast(value),
        };
        AssetReference::new(reference.id, version, reference.hash)
    }
}

pub(crate) fn reference<'de, D: Deserializer<'de>>(input: D) -> Result<AssetReference, D::Error> {
    Reference::deserialize(input).map(Into::into)
}

pub(crate) fn optional_reference<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<AssetReference>, D::Error> {
    Ok(Option::<Reference>::deserialize(input)?.map(Into::into))
}

pub(crate) fn references<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<Vec<AssetReference>, D::Error> {
    Ok(Vec::<Reference>::deserialize(input)?
        .into_iter()
        .map(Into::into)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ResolvedVoxelSurfaceMapping, TextureFilter, VoxelAlphaMode, VoxelSurfaceResolutionError,
    };

    fn id(text: &str) -> AssetId {
        AssetId::parse(text).unwrap()
    }

    const CATALOG: &str = r#"{"entries": [
        {"id": "texture/stone", "version": 2, "hash": "aa01", "label": "Stone",
         "texture": {"width": 32, "height": 32, "filter": "nearestMipmapped", "wrap": "clamp"}},
        {"id": "sprite-sheet/ground", "version": 1,
         "voxelAtlas": {"schemaVersion": 1, "texture": {"id": "texture/stone"},
           "regions": [{"id": "stone", "contentMin": [1, 1], "contentExtent": [30, 30],
             "padding": {"left": 1, "right": 1, "bottom": 1, "top": 1}, "inset": "halfTexel"}]}},
        {"id": "material/stone", "version": 1,
         "material": {
           "authority": {"solid": true, "collidable": true, "occludes": true,
             "structuralClass": "structural"},
           "style": {"color": [1, 0.5, 0.25, 1], "texture": null, "textureTint": [1, 1, 1, 1],
             "emissionColor": [0, 0, 0, 1], "roughness": 0.5, "emissive": 0, "uvStrategy": "atlas",
             "voxelSurface": {"schemaVersion": 1,
               "mapping": {"kind": "atlas",
                 "atlas": {"id": "sprite-sheet/ground", "version": {"req": "atLeast", "value": 1}},
                 "region": "stone", "tileScaleCells": [1, 2], "tileOriginCells": [0, 0]},
               "alphaMode": {"kind": "mask", "cutoff": 0.5}}}}}
    ]}"#;

    #[test]
    fn a_catalog_document_decodes_and_resolves_its_atlas_surface() {
        let catalog = decode_catalog(CATALOG).unwrap();
        // Entries come in id order, and an atlas or a surface depends on what
        // it names without listing it.
        assert_eq!(
            catalog
                .iter()
                .map(|entry| (
                    entry.id.as_str(),
                    entry
                        .dependencies
                        .iter()
                        .map(|it| it.id().as_str())
                        .collect()
                ))
                .collect::<Vec<(&str, Vec<&str>)>>(),
            [
                ("material/stone", vec!["sprite-sheet/ground"]),
                ("sprite-sheet/ground", vec!["texture/stone"]),
                ("texture/stone", vec![]),
            ]
        );
        let material = catalog.render_material(&id("material/stone")).unwrap();
        assert_eq!((material.color.g, material.roughness), (0.5, 0.5));
        let surface = material.voxel_surface.unwrap();
        assert_eq!(surface.filter, TextureFilter::NearestMipmapped);
        assert_eq!(surface.alpha_mode, VoxelAlphaMode::Mask { cutoff: 0.5 });
        let ResolvedVoxelSurfaceMapping::Atlas {
            texture_version,
            texture_hash,
            region,
            ..
        } = surface.mapping
        else {
            panic!("an atlas surface");
        };
        assert_eq!(texture_version, 2);
        assert_eq!(texture_hash.unwrap().as_str(), "aa01");
        assert_eq!(region.content_extent, [30, 30]);
    }

    #[test]
    fn a_reference_an_entry_no_longer_meets_is_stale() {
        let newer = CATALOG.replace("\"atLeast\", \"value\": 1", "\"exact\", \"value\": 9");
        assert_eq!(
            decode_catalog(&newer)
                .unwrap()
                .render_material(&id("material/stone")),
            Err(VoxelSurfaceResolutionError::StaleReference)
        );
    }

    #[test]
    fn a_decode_error_names_its_field() {
        let error = |from: &str, to: &str| decode_catalog(&CATALOG.replace(from, to)).unwrap_err();
        let wrap = error("\"clamp\"", "\"mirror\"");
        assert_eq!(wrap.path, "entries[0].texture.wrap");
        assert!(wrap.message.contains("mirror"), "{}", wrap.message);
        assert_eq!(error("\"aa01\"", "\"AA01\"").path, "entries[0].hash");
        assert_eq!(error("\"label\"", "\"lable\"").path, "entries[0].lable");
        assert_eq!(
            error("texture/stone\", ", "nothing\", ").path,
            "entries[0].id"
        );
    }
}
