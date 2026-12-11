//! Recorded-audio containers, declared by a clip's file extension. Decoding
//! belongs to render-audio.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioContainer {
    Wave,
    Vorbis,
    Opus,
    Mp3,
    Flac,
}

impl AudioContainer {
    pub const ALL: [Self; 5] = [Self::Wave, Self::Vorbis, Self::Opus, Self::Mp3, Self::Flac];

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Wave => ".wav",
            Self::Vorbis => ".ogg",
            Self::Opus => ".opus",
            Self::Mp3 => ".mp3",
            Self::Flac => ".flac",
        }
    }

    pub const fn media_type(self) -> &'static str {
        match self {
            Self::Wave => "audio/wav",
            Self::Vorbis | Self::Opus => "audio/ogg",
            Self::Mp3 => "audio/mpeg",
            Self::Flac => "audio/flac",
        }
    }

    /// The container a clip's path declares by its extension: `.ogg` is
    /// Vorbis and `.opus` is Opus. `None` for any other extension.
    pub fn from_path(path: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|container| path.ends_with(container.extension()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extension_declares_the_container() {
        for container in AudioContainer::ALL {
            assert_eq!(
                AudioContainer::from_path(&format!("music/theme{}", container.extension())),
                Some(container)
            );
        }
        assert_eq!(AudioContainer::from_path("voice.m4a"), None);
    }
}
