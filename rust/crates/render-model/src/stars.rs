//! Star catalogues: the stars a star field (`StarsDescriptor`) draws. A
//! product's content holds one as `*.stars.json`; the Engine admits it into
//! a packed binary resource the renderer reads.
//!
//! The content format is JSON: `{"format": "rusty.stars.v1", "stars": [[x,
//! y, z, magnitude, r, g, b], ...]}`. `x, y, z` is toward the star in the
//! catalogue's frame (any length), `magnitude` astronomical (smaller is
//! brighter) and `r, g, b` its linear colour. Content is trusted: the file's
//! extension declares the format, and no value is checked.

use serde::Deserialize;

/// A star field's limiting magnitude runs within this either side of 0.
pub const MAX_STAR_MAGNITUDE: f32 = 30.0;

/// The packed resource is seven little-endian `f32`s a star: unit
/// direction, magnitude, colour.
const STAR_FLOATS: usize = 7;

/// One star: toward it (unit length) in the catalogue's frame, its
/// magnitude and its linear colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Star {
    pub direction: [f32; 3],
    pub magnitude: f32,
    pub color: [f32; 3],
}

#[derive(Deserialize)]
struct CatalogueJson {
    stars: Vec<[f32; STAR_FLOATS]>,
}

/// Parse a catalogue's content, directions made unit length. Its error is
/// the JSON's: content that does not decode has no stars to read.
pub fn parse_star_catalogue(bytes: &[u8]) -> Result<Vec<Star>, String> {
    let json: CatalogueJson = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    Ok(json
        .stars
        .iter()
        .map(|[x, y, z, magnitude, r, g, b]| {
            let length = (x * x + y * y + z * z).sqrt();
            Star {
                direction: [x / length, y / length, z / length],
                magnitude: *magnitude,
                color: [*r, *g, *b],
            }
        })
        .collect())
}

/// The packed resource of parsed stars.
pub fn pack_star_catalogue(stars: &[Star]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(stars.len() * STAR_FLOATS * 4);
    for star in stars {
        for value in star
            .direction
            .iter()
            .chain([star.magnitude].iter())
            .chain(star.color.iter())
        {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    bytes
}

/// The stars of a packed resource (`pack_star_catalogue`).
pub fn unpack_star_catalogue(bytes: &[u8]) -> Vec<Star> {
    bytes
        .as_chunks::<{ STAR_FLOATS * 4 }>()
        .0
        .iter()
        .map(|star| {
            let value = |index: usize| {
                f32::from_le_bytes(star[index * 4..][..4].try_into().expect("four bytes"))
            };
            Star {
                direction: [value(0), value(1), value(2)],
                magnitude: value(3),
                color: [value(4), value(5), value(6)],
            }
        })
        .collect()
}

/// A star field drawn in the sky: the stars of the catalogue resource
/// `catalogue` (`pack_star_catalogue`), turned into the world by
/// `orientation` (a unit quaternion, x y z w), those brighter than
/// `limiting_magnitude` shown, rolling off over half a magnitude, scaled by
/// `brightness` and twinkling by `twinkle` (0 to 1); and the texture `band`
/// (2:1 equirectangular in the catalogue's frame, the Milky Way) added at
/// `band_strength` (0 to 1).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StarsDescriptor {
    pub catalogue: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub band: Option<String>,
    pub orientation: [f32; 4],
    pub limiting_magnitude: f32,
    pub brightness: f32,
    pub band_strength: f32,
    pub twinkle: f32,
}

impl StarsDescriptor {
    /// The largest brightness a product may set.
    pub const MAX_BRIGHTNESS: f32 = 1000.0;

    /// A catalogue named, a finite orientation with some length, a finite
    /// limiting magnitude within `±MAX_STAR_MAGNITUDE`, a brightness within
    /// `0..=MAX_BRIGHTNESS`, and a band strength and twinkle within `0..=1`.
    pub fn valid(&self) -> bool {
        let unit = 0.0..=1.0;
        let length_squared: f32 = self.orientation.iter().map(|value| value * value).sum();
        !self.catalogue.is_empty()
            && self.band.as_ref().is_none_or(|band| !band.is_empty())
            && self.orientation.iter().all(|value| value.is_finite())
            && length_squared > 0.0
            && self.limiting_magnitude.is_finite()
            && self.limiting_magnitude.abs() <= MAX_STAR_MAGNITUDE
            && (0.0..=Self::MAX_BRIGHTNESS).contains(&self.brightness)
            && unit.contains(&self.band_strength)
            && unit.contains(&self.twinkle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_catalogue_parses_packs_and_unpacks() {
        let json = br#"{"format": "rusty.stars.v1", "stars": [[0, 2, 0, 1.5, 1, 0.9, 0.8], [3, 0, 4, -1, 0.7, 0.8, 1]]}"#;
        let stars = parse_star_catalogue(json).expect("valid");
        assert_eq!(stars[0].direction, [0.0, 1.0, 0.0]);
        assert_eq!(stars[1].direction, [0.6, 0.0, 0.8]);
        assert_eq!(unpack_star_catalogue(&pack_star_catalogue(&stars)), stars);
    }

    /// Trusted content: another format name, no stars, and values outside
    /// any range are read as written; only content that does not decode
    /// is refused.
    #[test]
    fn a_catalogue_is_read_as_written() {
        let read = |json: &str| parse_star_catalogue(json.as_bytes());
        assert_eq!(
            read(r#"{"format": "other", "stars": [[0, 1, 0, 99, -1, 20, 1]]}"#).unwrap(),
            [Star {
                direction: [0.0, 1.0, 0.0],
                magnitude: 99.0,
                color: [-1.0, 20.0, 1.0],
            }]
        );
        assert_eq!(read(r#"{"stars": []}"#).unwrap(), []);
        assert!(read(r#"{"stars": [[0, 1, 0]]}"#).is_err());
    }
}
