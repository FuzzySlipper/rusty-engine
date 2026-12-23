//! Scattered instances: one retained node draws many copies of a static mesh.
//!
//! A scatter patch is grass, stones or flowers over one piece of ground: the
//! Engine places them (`render-projection` `voxel_scatter`) and the renderer
//! draws the patch's copies of each mesh group as one instanced draw, culled
//! by the patch's bounds. The copies are rows of the patch, not nodes: they
//! are never picked, moved, parented or collided with one by one.

use serde::{Deserialize, Serialize};

use crate::{MeshMaterialSlot, ShadowCasting};

/// The most copies one patch may hold.
pub const MAX_SCATTER_PATCH_INSTANCES: usize = 65_536;

/// One copy of the patch's mesh, in the patch node's space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScatterInstance {
    pub translation: [f32; 3],
    /// Unit quaternion (x, y, z, w).
    pub rotation: [f32; 4],
    /// Uniform scale; positive.
    pub scale: f32,
    /// Linear colour multiplied into the material's colour.
    pub tint: [f32; 3],
    /// Where the copy falls among its patch's copies, 0 to 1, drawn from its
    /// spot: thinning keeps copies whose rank is below the share it keeps.
    #[serde(default)]
    pub rank: f32,
}

impl crate::packed::Packed for ScatterInstance {
    const SIZE: usize = 12 * 4;
    fn put(&self, bytes: &mut Vec<u8>) {
        let values = (self.translation.iter())
            .chain(&self.rotation)
            .chain([&self.scale])
            .chain(&self.tint)
            .chain([&self.rank]);
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    fn get(bytes: &[u8]) -> Self {
        let at = |i: usize| <f32 as crate::packed::Packed>::get(&bytes[i * 4..i * 4 + 4]);
        Self {
            translation: [at(0), at(1), at(2)],
            rotation: [at(3), at(4), at(5), at(6)],
            scale: at(7),
            tint: [at(8), at(9), at(10)],
            rank: at(11),
        }
    }
}

/// The most levels of detail a patch has beyond its own mesh.
pub const MAX_SCATTER_LODS: usize = 3;

/// The most points a thinning profile has.
pub const MAX_SCATTER_THINNING_POINTS: usize = 4;

/// How a level that draws its mesh as cards bakes and draws them: the
/// renderer draws the mesh from a grid of `views` by `views` directions
/// around it, `texels` a side each, and a copy is a quad facing the eye that
/// looks up what the mesh shows from there. Its size decides its memory
/// (12 bytes a texel and a third more for the smaller levels), once for each
/// mesh and the materials it draws with, however many copies there are.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScatterImpostor {
    /// Views a side of the grid, 2 to 32.
    pub views: u16,
    /// Texels a side of a view, a multiple of 8 from 16 to 1024; fewer
    /// where the device's textures are smaller.
    pub texels: u16,
    /// How many degrees below level the lowest views look up from, 0 to 90:
    /// a camera lower than that sees them from there.
    pub lowest_elevation: f32,
    /// Mix the three views around the eye's direction, so a copy turns
    /// smoothly as the eye moves round it; without, the nearest view alone,
    /// at a third of the texture reads.
    pub blend: bool,
    /// Write the depth of the mesh it shows, for a level near enough that
    /// where a copy meets the ground and its neighbours shows; without, the
    /// quad's, which the GPU can reject before shading.
    pub depth: bool,
}

impl Default for ScatterImpostor {
    fn default() -> Self {
        Self {
            views: 12,
            texels: 64,
            lowest_elevation: 30.0,
            blend: true,
            depth: false,
        }
    }
}

/// A farther level of detail: from `start` metres from the camera, copies
/// draw `asset` (its slots bound as `material_overrides` say) in place of
/// the level before, the two crossfading over the patch's `lod_band` metres
/// before `start`. With a `size`, the level starts instead where a copy has
/// shrunk to it: the share of the view's height that the copy's reach from
/// its origin fills, whatever its scale, its distance and the field of view,
/// crossfading over the last `lod_size_band` of the size. With `impostor`,
/// the level draws `asset` as cards.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScatterLod {
    pub asset: String,
    pub material_overrides: Vec<MeshMaterialSlot>,
    pub start: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub size: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impostor: Option<ScatterImpostor>,
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

/// The most things a patch casts shadows as.
pub const MAX_SCATTER_CASTERS: usize = 4;

/// What copies cast shadows as where a shadow map shows them small: `asset`,
/// or cards of it facing the light, for a copy whose reach covers at most
/// `texels` texels of the map (the first of a patch's casters: whatever it
/// covers). A copy casts as one of them, whatever level it draws at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScatterCaster {
    pub asset: String,
    pub material_overrides: Vec<MeshMaterialSlot>,
    pub texels: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impostor: Option<ScatterImpostor>,
}

/// Coverage-preserving thinning: the share of copies kept by distance from
/// the camera, through `points` (distance, share) in increasing distance,
/// linear between them and level beyond them. A copy is kept while its rank
/// is below the share, and grows by the inverse square root of the share (at
/// most `max_scale`), so the ground stays as covered while the count falls.
/// No points keeps every copy.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScatterThinning {
    pub points: Vec<[f32; 2]>,
    pub max_scale: f32,
}

impl ScatterThinning {
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }
}

/// Copies shrink into their origin between `start` and `end` metres from the
/// camera and are gone beyond `end`; `end` 0 keeps them whole at any
/// distance. Nearer than `near_start` they are gone too, and they grow back
/// to whole by `near_end` (equal: whole from `near_start`); `near_end` 0
/// keeps them whole however near. A copy another patch hands over to at
/// some distance (`render_projection::vegetation`) fades in where the
/// other fades out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScatterFade {
    pub start: f32,
    pub end: f32,
    #[serde(default)]
    pub near_start: f32,
    #[serde(default)]
    pub near_end: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScatterPatchDescriptor {
    /// The static mesh every copy draws.
    pub asset: String,
    pub material_overrides: Vec<MeshMaterialSlot>,
    /// In a binary format, the copies' twelve floats each as bytes
    /// (`packed`).
    #[serde(with = "crate::packed")]
    pub instances: Vec<ScatterInstance>,
    #[serde(default)]
    pub fade: ScatterFade,
    /// Whether the copies cast shadows (`Cast` by default).
    #[serde(default, skip_serializing_if = "ShadowCasting::is_cast")]
    pub shadow_casting: ShadowCasting,
    /// Farther levels of detail, in increasing `start`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lods: Vec<ScatterLod>,
    /// How many metres before a level's start it crossfades with the one
    /// before.
    #[serde(default)]
    pub lod_band: f32,
    /// The same for a level that starts at a size, as a share of it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lod_size_band: f32,
    /// What the copies cast shadows as, in decreasing `texels`; none: as the
    /// level each draws at, or its last mesh level where that is cards.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub casters: Vec<ScatterCaster>,
    #[serde(default, skip_serializing_if = "ScatterThinning::is_empty")]
    pub thinning: ScatterThinning,
}

/// What a layer's levels and thinning were found to be: refused, or
/// perceived and drawn as given, levels and points past the most ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScatterPatchError {
    /// A start, size or band not finite (refused); too many levels, starts
    /// not increasing past the band, sizes not decreasing, or a negative
    /// band (taken).
    InvalidLods,
    /// A caster's texels not finite (refused); too many casters, or their
    /// texels not decreasing (taken).
    InvalidCasters,
    /// A distance or share not finite (refused); too many points, distances
    /// not increasing or shares outside (0, 1] (taken).
    InvalidThinning,
}

/// Levels of detail and thinning, checked where they enter. Refused where
/// a band, start, thinning distance or share is not finite: the selection
/// passes blend the crossfade over the band and scale a kept copy by
/// `inverseSqrt(share)` between interpolated distances, so a non-finite
/// one gives a NaN copy transform every frame, the ray-traced instances'
/// included. Otherwise what is perceived, drawn as given: a start or
/// distance out of order is only compared against, a share outside (0, 1]
/// thins or keeps, and the renderer reads at most `MAX_SCATTER_LODS`
/// levels and `MAX_SCATTER_THINNING_POINTS` points and a maximum scale of
/// at least 1.
pub fn validate_detail(
    lods: &[ScatterLod],
    [band, size_band]: [f32; 2],
    casters: &[ScatterCaster],
    thinning: &ScatterThinning,
) -> Result<Option<ScatterPatchError>, ScatterPatchError> {
    if !(band.is_finite()
        && size_band.is_finite()
        && (lods.iter()).all(|lod| lod.start.is_finite() && lod.size.is_finite()))
    {
        return Err(ScatterPatchError::InvalidLods);
    }
    if !casters.iter().all(|caster| caster.texels.is_finite()) {
        return Err(ScatterPatchError::InvalidCasters);
    }
    if !thinning
        .points
        .iter()
        .flatten()
        .all(|value| value.is_finite())
    {
        return Err(ScatterPatchError::InvalidThinning);
    }
    let mut floor = band;
    let mut size = f32::INFINITY;
    let starts_rise = lods.iter().all(|lod| {
        if lod.size > 0.0 {
            let falls = lod.size * (1.0 + size_band) <= size;
            size = lod.size;
            return falls;
        }
        let rises = lod.start > floor;
        floor = lod.start + band;
        rises
    });
    if lods.len() > MAX_SCATTER_LODS || band < 0.0 || size_band < 0.0 || !starts_rise {
        return Ok(Some(ScatterPatchError::InvalidLods));
    }
    let farther = casters.get(1..).unwrap_or_default();
    if casters.len() > MAX_SCATTER_CASTERS
        || !farther.is_sorted_by(|one, next| one.texels > next.texels)
    {
        return Ok(Some(ScatterPatchError::InvalidCasters));
    }
    let mut last = -1.0;
    let points_rise = thinning.points.iter().all(|&[distance, share]| {
        let rises = distance > last;
        last = distance;
        rises && share > 0.0 && share <= 1.0
    });
    if thinning.points.len() > MAX_SCATTER_THINNING_POINTS || !points_rise {
        return Ok(Some(ScatterPatchError::InvalidThinning));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_rising_past_their_band_and_thinning_keeping_a_share_are_well_formed() {
        let lod = |start: f32| ScatterLod {
            asset: "mesh/grass-far".into(),
            material_overrides: Vec::new(),
            start,
            size: 0.0,
            impostor: None,
        };
        let validate_detail = |lods: &[ScatterLod], band: f32, thinning: &ScatterThinning| {
            validate_detail(lods, [band, 0.25], &[], thinning)
        };
        let shrunk = |size: f32| ScatterLod { size, ..lod(0.0) };
        assert_eq!(
            validate_detail(
                &[lod(10.0), shrunk(0.2), shrunk(0.1)],
                4.0,
                &ScatterThinning::default()
            ),
            Ok(None)
        );
        assert_eq!(
            validate_detail(
                &[shrunk(0.1), shrunk(0.09)],
                4.0,
                &ScatterThinning::default()
            ),
            Ok(Some(ScatterPatchError::InvalidLods))
        );
        let none = ScatterThinning::default();
        assert_eq!(
            validate_detail(&[lod(10.0), lod(20.0)], 4.0, &none),
            Ok(None)
        );
        for lods in [
            vec![lod(10.0), lod(13.0)],
            vec![lod(3.0)],
            vec![lod(10.0), lod(20.0), lod(30.0), lod(40.0)],
        ] {
            assert_eq!(
                validate_detail(&lods, 4.0, &none),
                Ok(Some(ScatterPatchError::InvalidLods))
            );
        }
        let thinning = |points: Vec<[f32; 2]>| ScatterThinning {
            points,
            max_scale: 2.0,
        };
        assert_eq!(
            validate_detail(&[], 0.0, &thinning(vec![[20.0, 1.0], [60.0, 0.25]])),
            Ok(None)
        );
        for points in [vec![[60.0, 0.25], [20.0, 1.0]], vec![[20.0, 0.0]]] {
            assert_eq!(
                validate_detail(&[], 0.0, &thinning(points)),
                Ok(Some(ScatterPatchError::InvalidThinning))
            );
        }
        // Not finite, a band, start, distance or share would make a NaN copy
        // transform: refused.
        assert_eq!(
            validate_detail(&[lod(10.0)], f32::INFINITY, &none),
            Err(ScatterPatchError::InvalidLods)
        );
        assert_eq!(
            validate_detail(&[lod(f32::NAN)], 0.0, &none),
            Err(ScatterPatchError::InvalidLods)
        );
        for points in [vec![[f32::INFINITY, 0.5]], vec![[20.0, f32::NAN]]] {
            assert_eq!(
                validate_detail(&[], 0.0, &thinning(points)),
                Err(ScatterPatchError::InvalidThinning)
            );
        }
    }

    #[test]
    fn a_patch_from_before_ranks_and_levels_reads_as_before() {
        let old = r#"{"asset":"mesh/grass","materialOverrides":[],"instances":[{"translation":[0,0,0],"rotation":[0,0,0,1],"scale":1,"tint":[1,1,1]}]}"#;
        let read: ScatterPatchDescriptor = serde_json::from_str(old).unwrap();
        assert_eq!(read.instances[0].rank, 0.0);
        assert!(read.lods.is_empty() && read.thinning.is_empty());
        let json = serde_json::to_string(&read).unwrap();
        assert_eq!(
            serde_json::from_str::<ScatterPatchDescriptor>(&json).unwrap(),
            read
        );
    }
}
