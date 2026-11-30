use std::{fs, io, path::Path};

use crate::Error;

/// The file in a content bundle's root (or a directory `pack_content` packs)
/// that names files left out of it. It is always left out itself.
pub const EXCLUDE_FILE: &str = ".rusty-exclude";

/// The files a bundle root's [`EXCLUDE_FILE`] leaves out: one pattern per
/// line, matched against each file's root-relative `/`-separated path. A
/// `**` segment matches zero or more whole segments; any other segment
/// matches one segment, `*` matching any run of characters in it and every
/// other character itself, compared ordinally. Blank lines and lines starting
/// with `#` are skipped. The SDK's staging task carries a copy of this rule
/// (`RustyEngineContentExcludeTask.cs`) and the C# SDK guide documents it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Exclusion {
    patterns: Vec<Vec<String>>,
}

impl Exclusion {
    /// The exclusion `root` declares; none when it has no [`EXCLUDE_FILE`].
    pub fn read(root: &Path) -> Result<Self, Error> {
        let path = root.join(EXCLUDE_FILE);
        match fs::read_to_string(&path) {
            Ok(text) => Ok(Self::parse(text.trim_start_matches('\u{feff}'))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(Error::Io { path, error }),
        }
    }

    pub fn parse(text: &str) -> Self {
        let patterns = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| line.split('/').map(str::to_owned).collect())
            .collect();
        Self { patterns }
    }

    /// Whether the file at root-relative `path` is left out.
    pub fn excludes(&self, path: &str) -> bool {
        if path == EXCLUDE_FILE {
            return true;
        }
        let segments: Vec<&str> = path.split('/').collect();
        self.patterns
            .iter()
            .any(|pattern| matches(pattern, &segments))
    }
}

fn matches(pattern: &[String], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((first, rest)) if first == "**" => {
            (0..=path.len()).any(|skip| matches(rest, &path[skip..]))
        }
        Some((first, rest)) => path
            .split_first()
            .is_some_and(|(name, tail)| segment(first, name) && matches(rest, tail)),
    }
}

/// Whether one name matches one pattern segment, `*` matching any run.
fn segment(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchored_segments_with_star_and_double_star() {
        let exclusion = Exclusion::parse(
            "# authoring sources\r\nsource/**\r\n\n  **/Thumbs.db  \nsprites/*.psd\nnotes/a*b*c.txt\n",
        );
        for excluded in [
            ".rusty-exclude",
            "source/x.png",
            "source/puppets/rig/build/out.bin",
            "Thumbs.db",
            "sprites/deep/Thumbs.db",
            "sprites/y.psd",
            "sprites/.psd",
            "notes/abc.txt",
            "notes/a-b-b-c.txt",
        ] {
            assert!(exclusion.excludes(excluded), "{excluded}");
        }
        for kept in [
            "sprites/y.png",
            "sprites/source/x.png",
            "sources/x.png",
            "thumbs.db",
            "sprites/deep/y.psd",
            "notes/ab.txt",
            "notes/abc.txt.bak",
            "deep/.rusty-exclude",
            "# authoring sources",
        ] {
            assert!(!exclusion.excludes(kept), "{kept}");
        }
        assert!(!Exclusion::default().excludes("source/x.png"));
    }
}
