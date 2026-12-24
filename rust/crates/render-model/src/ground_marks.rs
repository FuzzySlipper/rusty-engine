//! Soft ground a scene shows, and the marks pressed into it: the grid
//! `svc_ground_marks` keeps them on, where it stands in the scene, and how
//! each ground looks where it is trodden.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The terrain layers a material tells apart, for [`GroundMarksDescriptor::surfaces`].
pub const SOFT_LAYERS: usize = 32;

/// A soft ground: a layer some way deep that lies over the ground.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SoftGroundDescriptor {
    /// How deep it lies, metres. A heightfield is drawn this far over its
    /// samples where the ground is wholly this one, and by its share where
    /// layers blend.
    pub depth: f32,
    /// The share of that no mark goes into, 0 to 1.
    pub firm: f32,
    /// Its colour where it is trodden, as a share of the surface's own.
    pub pressed_color: [f32; 3],
    /// Its roughness there.
    pub pressed_roughness: f32,
    /// How deep water stands in a mark pressed all the way, metres.
    pub water: f32,
}

impl Default for SoftGroundDescriptor {
    fn default() -> Self {
        Self {
            depth: 0.0,
            firm: 0.0,
            pressed_color: [1.0; 3],
            pressed_roughness: 1.0,
            water: 0.0,
        }
    }
}

/// The soft grounds of a scene and the grid of their marks, whose tiles are
/// placed one by one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroundMarksDescriptor {
    /// Where the grid's origin stands in the scene, metres.
    pub origin: [f64; 3],
    /// A cell's width, metres.
    pub cell_size: f64,
    /// How high a level of marks is where grounds lie one over another; 0 is
    /// one level.
    #[serde(default)]
    pub level_height: f64,
    /// The soft grounds by id, from 1.
    pub grounds: Vec<SoftGroundDescriptor>,
    /// The soft ground (0 none) of each material that has one: of its first
    /// terrain layer, which is the material itself, and on.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub surfaces: BTreeMap<String, [u8; SOFT_LAYERS]>,
    /// The soft ground that the snow cover is (`SetSnow`), 0 none: over what
    /// else lies there, as deep as the snow covers.
    #[serde(default)]
    pub snow: u8,
    /// The marks are drawn in square steps of the world, this many a metre,
    /// as crisp pixel textures are; 0 draws them smooth.
    #[serde(default)]
    pub texels_per_metre: f32,
}

impl Default for GroundMarksDescriptor {
    fn default() -> Self {
        let grid = svc_ground_marks::Grid::default();
        Self {
            origin: [0.0; 3],
            cell_size: grid.cell_size,
            level_height: grid.level_height,
            grounds: Vec::new(),
            surfaces: BTreeMap::new(),
            snow: 0,
            texels_per_metre: 0.0,
        }
    }
}

impl GroundMarksDescriptor {
    /// The deepest of its grounds, with a snow cover over it, metres.
    pub fn deepest(&self) -> f32 {
        let deeper = |deep: f32, ground: &SoftGroundDescriptor| deep.max(ground.depth);
        let cover = self.snow_cover().map_or(0.0, |snow| snow.depth.max(0.0));
        self.grounds.iter().fold(0.0, deeper) + cover
    }

    /// The soft ground that the snow cover is.
    pub fn snow_cover(&self) -> Option<&SoftGroundDescriptor> {
        self.grounds.get(usize::from(self.snow).checked_sub(1)?)
    }
}
