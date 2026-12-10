//! Catalogs for modular face layers, canonical garment textures, and fitted wardrobe pieces.

use std::collections::BTreeMap;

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

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WardrobeFitSpec {
    #[serde(rename = "rotDeg", default)]
    pub rot_deg: [f32; 3],
    #[serde(rename = "scaleMult", default = "default_one3")]
    pub scale_mult: [f32; 3],
    #[serde(rename = "offsetM", default)]
    pub offset_m: [f32; 3],
}

fn default_one3() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

impl Default for WardrobeFitSpec {
    fn default() -> Self {
        Self {
            rot_deg: [0.0; 3],
            scale_mult: [1.0; 3],
            offset_m: [0.0; 3],
        }
    }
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

/// Resolved runtime wardrobe attachment ready for `rusty-engine` to mount on a Mixamo-22 joint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WardrobeMount {
    pub slot: String,
    pub piece_id: String,
    /// Relative path to `.glb` inside the `parahuman-data/1` bundle.
    pub glb_rel_path: String,
    /// Target Mixamo-22 joint ID (`mixamorig:Head`, `mixamorig:Hips`, `mixamorig:LeftFoot`, etc.).
    pub attach_joint: String,
    /// Optional mirrored side (`"L"` / `"R"` for paired boots, pauldrons, bracers).
    pub side: Option<String>,
    pub scale: [f32; 3],
    pub offset_m: [f32; 3],
    pub rot_deg: [f32; 3],
    /// Skin region IDs occluded by this piece that the renderer may cull.
    pub hide_skin_regions: Vec<u8>,
}

/// Resolve Mixamo-22 attachment descriptors for all equipped wardrobe slots on a character.
pub fn resolve_wardrobe_mounts(
    equipped: &BTreeMap<String, String>,
    wardrobe: &WardrobeIndex,
    head_bounds_m: [f32; 3],
) -> Vec<WardrobeMount> {
    let mut mounts = Vec::new();
    for (slot, piece_id) in equipped {
        if piece_id.is_empty() {
            continue;
        }
        let Some(entry) = wardrobe.find(slot, piece_id) else {
            continue;
        };
        let fit = entry.fit.clone().unwrap_or_default();
        let glb_rel_path = format!("wardrobe/{}", entry.file);

        match slot.as_str() {
            "hair" | "helmet" => {
                mounts.push(WardrobeMount {
                    slot: slot.clone(),
                    piece_id: piece_id.clone(),
                    glb_rel_path,
                    attach_joint: "mixamorig:Head".to_owned(),
                    side: None,
                    scale: [
                        head_bounds_m[0] * fit.scale_mult[0],
                        head_bounds_m[1] * fit.scale_mult[1],
                        head_bounds_m[2] * fit.scale_mult[2],
                    ],
                    offset_m: fit.offset_m,
                    rot_deg: fit.rot_deg,
                    hide_skin_regions: Vec::new(),
                });
            }
            "belt" => {
                mounts.push(WardrobeMount {
                    slot: slot.clone(),
                    piece_id: piece_id.clone(),
                    glb_rel_path,
                    attach_joint: "mixamorig:Hips".to_owned(),
                    side: None,
                    scale: fit.scale_mult,
                    offset_m: fit.offset_m,
                    rot_deg: fit.rot_deg,
                    hide_skin_regions: Vec::new(),
                });
            }
            "boots" => {
                for (side, joint, sign, region) in [
                    ("L", "mixamorig:LeftFoot", 1.0f32, 9u8),
                    ("R", "mixamorig:RightFoot", -1.0f32, 10u8),
                ] {
                    mounts.push(WardrobeMount {
                        slot: slot.clone(),
                        piece_id: piece_id.clone(),
                        glb_rel_path: glb_rel_path.clone(),
                        attach_joint: joint.to_owned(),
                        side: Some(side.to_owned()),
                        scale: [
                            fit.scale_mult[0]
                                * if entry.mirror && side == "R" {
                                    -1.0
                                } else {
                                    1.0
                                },
                            fit.scale_mult[1],
                            fit.scale_mult[2],
                        ],
                        offset_m: [fit.offset_m[0] * sign, fit.offset_m[1], fit.offset_m[2]],
                        rot_deg: fit.rot_deg,
                        hide_skin_regions: vec![region],
                    });
                }
            }
            "pauldrons" => {
                for (side, joint, sign) in [
                    ("L", "mixamorig:LeftArm", 1.0f32),
                    ("R", "mixamorig:RightArm", -1.0f32),
                ] {
                    mounts.push(WardrobeMount {
                        slot: slot.clone(),
                        piece_id: piece_id.clone(),
                        glb_rel_path: glb_rel_path.clone(),
                        attach_joint: joint.to_owned(),
                        side: Some(side.to_owned()),
                        scale: [
                            fit.scale_mult[0]
                                * if entry.mirror && side == "R" {
                                    -1.0
                                } else {
                                    1.0
                                },
                            fit.scale_mult[1],
                            fit.scale_mult[2],
                        ],
                        offset_m: [fit.offset_m[0] * sign, fit.offset_m[1], fit.offset_m[2]],
                        rot_deg: fit.rot_deg,
                        hide_skin_regions: Vec::new(),
                    });
                }
            }
            "bracers" => {
                for (side, joint, sign) in [
                    ("L", "mixamorig:LeftForeArm", 1.0f32),
                    ("R", "mixamorig:RightForeArm", -1.0f32),
                ] {
                    mounts.push(WardrobeMount {
                        slot: slot.clone(),
                        piece_id: piece_id.clone(),
                        glb_rel_path: glb_rel_path.clone(),
                        attach_joint: joint.to_owned(),
                        side: Some(side.to_owned()),
                        scale: [
                            fit.scale_mult[0]
                                * if entry.mirror && side == "R" {
                                    -1.0
                                } else {
                                    1.0
                                },
                            fit.scale_mult[1],
                            fit.scale_mult[2],
                        ],
                        offset_m: [fit.offset_m[0] * sign, fit.offset_m[1], fit.offset_m[2]],
                        rot_deg: fit.rot_deg,
                        hide_skin_regions: Vec::new(),
                    });
                }
            }
            _ => {}
        }
    }
    mounts.sort_by(|a, b| a.slot.cmp(&b.slot).then(a.side.cmp(&b.side)));
    mounts
}
