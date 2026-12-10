//! Catalogs for modular face layers, canonical garment textures, and fitted wardrobe pieces.

use serde::{Deserialize, Serialize};

use crate::error::Result;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FaceLayerEntry {
    pub id: String,
    pub slot: String,
    pub label: String,
    pub file: String,
    #[serde(rename = "blendMode")]
    pub blend_mode: String,
    #[serde(rename = "defaultTint")]
    pub default_tint: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct FacesIndex {
    #[serde(default)]
    pub schema: String,
    #[serde(default)]
    pub layers: Vec<FaceLayerEntry>,
}

impl FacesIndex {
    pub fn from_bytes(raw: &[u8]) -> Result<Self> {
        Ok(serde_json::from_slice(raw)?)
    }

    pub fn find(&self, slot: &str, id: &str) -> Option<&FaceLayerEntry> {
        self.layers.iter().find(|l| l.slot == slot && l.id == id)
    }

    pub fn by_slot(&self, slot: &str) -> Vec<&FaceLayerEntry> {
        self.layers.iter().filter(|l| l.slot == slot).collect()
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GarmentTextureEntry {
    pub id: String,
    pub garment: String,
    pub slot: String,
    pub label: Option<String>,
    pub file: String,
    #[serde(default)]
    pub pixelated: bool,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct GarmentsIndex {
    #[serde(default)]
    pub schema: String,
    #[serde(default)]
    pub textures: Vec<GarmentTextureEntry>,
}

impl GarmentsIndex {
    pub fn from_bytes(raw: &[u8]) -> Result<Self> {
        Ok(serde_json::from_slice(raw)?)
    }

    pub fn find(&self, slot: &str, id: &str) -> Option<&GarmentTextureEntry> {
        self.textures.iter().find(|t| t.slot == slot && t.id == id)
    }
}

/// How a wardrobe piece is fitted to a body: Asset Studio's piece `fit`.
/// A value left out takes the fitter's default for the piece's slot.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WardrobeFitSpec {
    /// The side the piece was authored for, `"L"` or `"R"`.
    pub source_side: Option<String>,
    /// Euler angles in degrees, three.js `XYZ` order.
    #[serde(default)]
    pub rot_deg: [f32; 3],
    pub scale_mult: Option<[f32; 3]>,
    /// Metres at a 1.68 m body.
    pub offset_m: Option<[f32; 3]>,
    pub target_height_m: Option<f32>,
    pub target_width_m: Option<f32>,
    pub target_length_m: Option<f32>,
    pub cuff_flare: Option<f32>,
    pub radial_clearance_m: Option<f32>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WardrobeIndexEntry {
    pub id: String,
    pub slot: String,
    pub label: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub file: String,
    pub meta: Option<String>,
    #[serde(default)]
    pub mirror: bool,
    #[serde(default)]
    pub tris: usize,
    #[serde(default)]
    pub fit: Option<WardrobeFitSpec>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct WardrobeIndex {
    #[serde(default)]
    pub schema: String,
    #[serde(default)]
    pub pieces: Vec<WardrobeIndexEntry>,
}

impl WardrobeIndex {
    /// Reads the index and each piece's optional fit metadata, which `meta`
    /// returns by its path relative to the index.
    pub fn from_bytes<B: AsRef<[u8]>>(
        raw: &[u8],
        mut meta: impl FnMut(&str) -> Option<B>,
    ) -> Result<Self> {
        let mut idx: Self = serde_json::from_slice(raw)?;
        for p in &mut idx.pieces {
            if p.fit.is_none() {
                if let Some(meta_bytes) = p.meta.as_deref().and_then(&mut meta) {
                    #[derive(Deserialize)]
                    struct PieceMeta {
                        fit: Option<WardrobeFitSpec>,
                    }
                    if let Ok(pm) = serde_json::from_slice::<PieceMeta>(meta_bytes.as_ref()) {
                        p.fit = pm.fit;
                    }
                }
            }
        }
        Ok(idx)
    }

    pub fn find(&self, slot: &str, id: &str) -> Option<&WardrobeIndexEntry> {
        self.pieces.iter().find(|p| p.slot == slot && p.id == id)
    }

    pub fn by_slot(&self, slot: &str) -> Vec<&WardrobeIndexEntry> {
        self.pieces.iter().filter(|p| p.slot == slot).collect()
    }
}
