//! The product's Engine pair pin, the shared pair cache, and installing or
//! updating published pairs.
//!
//! A product pins exactly one pair with `<RustyEnginePackageVersion>` in its
//! `Directory.Build.props`. MSBuild reads that property for the package
//! reference; this module reads and rewrites the same element. Installed pairs
//! are immutable directories in one per-user cache, shared by every product.
//! A directory there exists only after its archive checksum and manifest
//! identity matched, so later builds and launches trust it without network
//! access or another payload pass.

use std::{
    env,
    fs::{self, File},
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use serde_json::Value;
use sha2::{Digest, Sha256};

pub const PIN_FILE: &str = "Directory.Build.props";
pub const PIN_ELEMENT: &str = "RustyEnginePackageVersion";
/// The repository's default product project, relative to the
/// `Directory.Build.props` that declares it.
pub const PROJECT_ELEMENT: &str = "RustyEngineProject";
/// The CLI's own settings, beside the installed pairs: `{"releases": <url>}`
/// names a release mirror (an HTTP base or a `file://` directory) instead of
/// GitHub. `install-rusty.sh --releases` writes it.
pub const CONFIG_FILE: &str = "config.json";
const DEFAULT_RELEASES: &str = "https://github.com/FuzzySlipper/rusty-engine/releases";
const RELEASE_METADATA: &str = "pair-release.json";
/// The platform this `rusty` installs pairs and runtime packs for.
pub(crate) const TARGET: &str = if cfg!(windows) {
    "win-x64"
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    "osx-arm64"
} else if cfg!(target_os = "macos") {
    "osx-x64"
} else {
    "linux-x64"
};
/// How many `releaseInfo.previous` links an update follows before it gives
/// the source comparison instead.
const MAX_NOTES_CHAIN: usize = 30;

pub fn releases_base() -> String {
    configured_releases().map_or_else(
        || DEFAULT_RELEASES.to_owned(),
        |value| value.trim_end_matches('/').to_owned(),
    )
}

/// The release mirror `config.json` names, if any. A config that cannot be
/// read as JSON is reported and ignored.
fn configured_releases() -> Option<String> {
    config_string("releases")
}

fn config_string(key: &str) -> Option<String> {
    config_value(key)?
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn config_value(key: &str) -> Option<serde_json::Value> {
    let path = cache_root().ok()?.join(CONFIG_FILE);
    let bytes = fs::read(&path).ok()?;
    match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(mut config) => Some(config[key].take()).filter(|value| !value.is_null()),
        Err(error) => {
            eprintln!("rusty: ignoring `{}`: {error}", path.display());
            None
        }
    }
}

/// `{"devIdleMinutes": <minutes>}`: how long a dev session may go unused
/// before it stops itself; 0 never. Unset, the CLI's default applies.
pub fn dev_idle_minutes() -> Option<u64> {
    let value = config_value("devIdleMinutes")?;
    let minutes = value.as_u64();
    if minutes.is_none() {
        eprintln!("rusty: ignoring devIdleMinutes {value}: it must be a whole number of minutes");
    }
    minutes
}

/// The directory `config.json` names as `{"localOutput": <dir>}`: this
/// machine keeps each checkout's build output and development state there
/// rather than in the checkout.
pub fn local_output() -> Option<PathBuf> {
    config_string("localOutput").map(PathBuf::from)
}

#[derive(Debug, Clone)]
pub struct Pin {
    pub file: PathBuf,
    pub version: String,
}

impl Pin {
    /// The nearest `Directory.Build.props` at or above `start` that declares
    /// the pin element, which is the file MSBuild imports for the product.
    pub fn find(start: &Path) -> Result<Option<Self>, String> {
        for directory in start.ancestors() {
            let file = directory.join(PIN_FILE);
            if !file.is_file() {
                continue;
            }
            let text = fs::read_to_string(&file).map_err(|error| {
                format!("RUSTY_PIN: could not read `{}`: {error}", file.display())
            })?;
            if let Some(version) = read_pin(&text)
                .map_err(|error| format!("RUSTY_PIN: `{}`: {error}", file.display()))?
            {
                return Ok(Some(Self { file, version }));
            }
        }
        Ok(None)
    }

    /// Rewrites only the pin element's value, leaving the rest of the file.
    pub fn write(&self, version: &str) -> Result<(), String> {
        validate_version(version)?;
        let text = fs::read_to_string(&self.file).map_err(|error| {
            format!(
                "RUSTY_PIN: could not read `{}`: {error}",
                self.file.display()
            )
        })?;
        let (start, end) = pin_value_range(&text)
            .map_err(|error| format!("RUSTY_PIN: `{}`: {error}", self.file.display()))?
            .ok_or_else(|| {
                format!(
                    "RUSTY_PIN: `{}` no longer declares <{PIN_ELEMENT}>",
                    self.file.display()
                )
            })?;
        let updated = format!("{}{version}{}", &text[..start], &text[end..]);
        let temporary = self.file.with_extension("props.rusty-update");
        fs::write(&temporary, updated)
            .and_then(|()| fs::rename(&temporary, &self.file))
            .map_err(|error| {
                let _ = fs::remove_file(&temporary);
                format!(
                    "RUSTY_PIN: could not rewrite `{}`: {error}",
                    self.file.display()
                )
            })
    }
}

/// The product project the nearest `Directory.Build.props` at or above
/// `start` that declares `<RustyEngineProject>` names. Either separator works,
/// so one checkout serves Windows and Linux.
pub fn default_project(start: &Path) -> Result<Option<PathBuf>, String> {
    for directory in start.ancestors() {
        let file = directory.join(PIN_FILE);
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let Some((from, to)) = element_value_range(&text, PROJECT_ELEMENT)
            .map_err(|error| format!("RUSTY_PROJECT: `{}`: {error}", file.display()))?
        else {
            continue;
        };
        let value = text[from..to].trim();
        let project = value
            .split(['/', '\\'])
            .filter(|part| !part.is_empty())
            .fold(directory.to_path_buf(), |path, part| path.join(part));
        if !project.is_file() {
            return Err(format!(
                "RUSTY_PROJECT: `{}` names <{PROJECT_ELEMENT}>{value}</{PROJECT_ELEMENT}>, but `{}` is not a file; fix it or pass --project",
                file.display(),
                project.display()
            ));
        }
        return Ok(Some(project));
    }
    Ok(None)
}

fn read_pin(text: &str) -> Result<Option<String>, String> {
    let Some((start, end)) = pin_value_range(text)? else {
        return Ok(None);
    };
    let version = text[start..end].trim();
    if version.contains("$(") {
        return Err(format!(
            "<{PIN_ELEMENT}> must be a literal pair version, not `{version}`"
        ));
    }
    validate_version(version)?;
    Ok(Some(version.to_owned()))
}

fn pin_value_range(text: &str) -> Result<Option<(usize, usize)>, String> {
    element_value_range(text, PIN_ELEMENT)
}

fn element_value_range(text: &str, element: &str) -> Result<Option<(usize, usize)>, String> {
    let open = format!("<{element}>");
    let close = format!("</{element}>");
    let mut occurrences = text.match_indices(&open);
    let Some((open_at, _)) = occurrences.next() else {
        return Ok(None);
    };
    if occurrences.next().is_some() {
        return Err(format!("declares <{element}> more than once; keep one"));
    }
    let start = open_at + open.len();
    let end = text[start..]
        .find(&close)
        .map(|offset| start + offset)
        .ok_or_else(|| format!("<{element}> is not closed"))?;
    Ok(Some((start, end)))
}

/// What a product's `Directory.Build.props` declares next to the pin, so every
/// restore (plain `dotnet` included) finds exactly the pinned SDK in the shared
/// cache and an uninstalled pin fails with the fix instead of NU1301.
pub const FEED_DECLARATION: &str = r#"    <RustyEngineCache Condition="'$(RustyEngineCache)' == '' and '$(XDG_CACHE_HOME)' != ''">$(XDG_CACHE_HOME)/rusty-engine</RustyEngineCache>
    <RustyEngineCache Condition="'$(RustyEngineCache)' == '' and '$(HOME)' != ''">$(HOME)/.cache/rusty-engine</RustyEngineCache>
    <RustyEngineCache Condition="'$(RustyEngineCache)' == ''">$(USERPROFILE)/.cache/rusty-engine</RustyEngineCache>
    <RestoreAdditionalProjectSources>$(RestoreAdditionalProjectSources);$(RustyEngineCache)/pairs/$(RustyEnginePackageVersion)/sdk-feed</RestoreAdditionalProjectSources>
  </PropertyGroup>
  <Target Name="RequireRustyEnginePair" BeforeTargets="Restore;_GenerateRestoreGraph" Condition="!Exists('$(RustyEngineCache)/pairs/$(RustyEnginePackageVersion)/sdk-feed')">
    <Error Text="Rusty Engine pair $(RustyEnginePackageVersion) is not installed: run `rusty install` in this repository." />
  </Target>"#;
const FEED_MARKER: &str = "/pairs/$(RustyEnginePackageVersion)/sdk-feed";
pub const EXACT_VERSION: &str = "[$(RustyEnginePackageVersion)]";
const PIN_PROPERTY: &str = "$(RustyEnginePackageVersion)";
const SHAPE_SKIPPED_DIRECTORIES: &[&str] = &[
    ".git",
    ".runtime",
    "bin",
    "obj",
    "node_modules",
    "target",
    "dist",
    "local",
];

/// Ways the product's project files let a restore pick the wrong SDK: the pair
/// feed is not declared beside the pin, or a `Rusty.Engine` reference is a
/// NuGet minimum rather than exactly the pin. With a selected project, only
/// that project, its `ProjectReference` closure, and the `.props`/`.targets`
/// files in their directories up to the pin are checked, so an unrelated
/// project in the same repository does not make the product unready.
pub fn shape_problems(pin: &Pin, project: Option<&Path>) -> Result<ProductShape, String> {
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    let props = fs::read_to_string(&pin.file).map_err(|error| {
        format!(
            "RUSTY_PIN: could not read `{}`: {error}",
            pin.file.display()
        )
    })?;
    if !props.contains(FEED_MARKER) {
        problems.push(format!(
            "`{}` does not declare the pinned pair's feed, so plain dotnet can restore a different Rusty.Engine. Add after the <{PIN_ELEMENT}> line (closing its PropertyGroup):\n{FEED_DECLARATION}",
            pin.file.display()
        ));
    }
    let root = pin.file.parent().unwrap_or(Path::new("."));
    let mut loose = Vec::new();
    match project {
        Some(project) => {
            for file in project_scope(project, root) {
                loose_references_in(&file, &mut loose);
            }
        }
        None => collect_loose_references(root, &mut loose)?,
    }
    for (file, version) in loose {
        if version.contains(PIN_PROPERTY) {
            problems.push(format!(
                "`{}` references Rusty.Engine as `{version}`, which NuGet treats as a minimum; use Version=\"{EXACT_VERSION}\"",
                file.display()
            ));
        } else {
            notes.push(format!(
                "`{}` references Rusty.Engine as `{version}`, outside the repository pin; rusty does not install or check it",
                file.display()
            ));
        }
    }
    Ok(ProductShape { problems, notes })
}

/// Problems make a product unready: its pin feed is not declared, or a
/// reference that follows the pin is a NuGet minimum. Notes name projects that
/// pin Rusty.Engine some other way (a retained prototype with its own
/// version); they are reported but do not affect the pinned product.
pub struct ProductShape {
    pub problems: Vec<String>,
    pub notes: Vec<String>,
}

fn collect_loose_references(
    directory: &Path,
    loose: &mut Vec<(PathBuf, String)>,
) -> Result<(), String> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Ok(());
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if !SHAPE_SKIPPED_DIRECTORIES.contains(&name.as_ref()) {
                collect_loose_references(&path, loose)?;
            }
            continue;
        }
        if !(name.ends_with(".csproj") || name.ends_with(".props") || name.ends_with(".targets")) {
            continue;
        }
        loose_references_in(&path, loose);
    }
    Ok(())
}

fn loose_references_in(path: &Path, loose: &mut Vec<(PathBuf, String)>) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    for version in rusty_engine_reference_versions(&text) {
        if version != EXACT_VERSION {
            loose.push((path.to_owned(), version));
        }
    }
}

/// The project, the projects it references (transitively), and every
/// `.props`/`.targets` file in their directories from the project up to `root`.
fn project_scope(project: &Path, root: &Path) -> Vec<PathBuf> {
    let mut projects: Vec<PathBuf> = Vec::new();
    let mut pending = vec![project.to_owned()];
    while let Some(next) = pending.pop() {
        let next = fs::canonicalize(&next).unwrap_or(next);
        if projects.contains(&next) {
            continue;
        }
        if let (Ok(text), Some(directory)) = (fs::read_to_string(&next), next.parent()) {
            for reference in project_references(&text) {
                pending.push(directory.join(reference.replace('\\', "/")));
            }
        }
        projects.push(next);
    }
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_owned());
    let mut files = projects.clone();
    for project in &projects {
        for directory in project.ancestors().skip(1) {
            if let Ok(entries) = fs::read_dir(directory) {
                for entry in entries.filter_map(Result::ok) {
                    let path = entry.path();
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if path.is_file()
                        && (name.ends_with(".props") || name.ends_with(".targets"))
                        && !files.contains(&path)
                    {
                        files.push(path);
                    }
                }
            }
            if directory == root {
                break;
            }
        }
    }
    files
}

/// The `Include` path of each `<ProjectReference>`.
fn project_references(text: &str) -> Vec<String> {
    let mut references = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("<ProjectReference") {
        rest = &rest[at + "<ProjectReference".len()..];
        let Some(end) = rest.find('>') else {
            break;
        };
        if let Some(include) = xml_attribute(&rest[..end], "Include") {
            references.push(include);
        }
    }
    references
}

/// The version each `PackageReference` or `PackageVersion` element names for
/// Rusty.Engine, through `Include` or `Update`, in any attribute order, from
/// its `Version` attribute or a child `<Version>` element.
fn rusty_engine_reference_versions(text: &str) -> Vec<String> {
    let mut versions = Vec::new();
    for element in ["PackageReference", "PackageVersion"] {
        let open = format!("<{element}");
        let mut rest = text;
        while let Some(at) = rest.find(&open) {
            rest = &rest[at + open.len()..];
            // `<PackageReferences` or similar is another element.
            if !rest.starts_with(|c: char| c.is_whitespace() || c == '/' || c == '>') {
                continue;
            }
            let Some(tag_end) = rest.find('>') else {
                break;
            };
            let tag = &rest[..tag_end];
            let package = xml_attribute(tag, "Include").or_else(|| xml_attribute(tag, "Update"));
            if package.is_none_or(|package| !package.trim().eq_ignore_ascii_case("Rusty.Engine")) {
                continue;
            }
            let version = xml_attribute(tag, "Version").or_else(|| {
                if tag.trim_end().ends_with('/') {
                    return None;
                }
                let body = &rest[tag_end + 1..];
                let body = &body[..body.find(&format!("</{element}"))?];
                let start = body.find("<Version>")? + "<Version>".len();
                Some(body[start..start + body[start..].find("</Version>")?].to_owned())
            });
            if let Some(version) = version {
                versions.push(version.trim().to_owned());
            }
        }
    }
    versions
}

/// An attribute's value from an XML start tag, in single or double quotes.
fn xml_attribute(tag: &str, name: &str) -> Option<String> {
    let mut search = tag;
    while let Some(at) = search.find(name) {
        let before = &search[..at];
        let after = search[at + name.len()..].trim_start();
        search = &search[at + name.len()..];
        if !before.ends_with(char::is_whitespace) {
            continue;
        }
        let Some(value) = after.strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let quote = value.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let value = &value[1..];
        return Some(value[..value.find(quote)?].to_owned());
    }
    None
}

pub fn validate_version(version: &str) -> Result<(), String> {
    let valid = !version.is_empty()
        && !version.starts_with('.')
        && version
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-'));
    if valid {
        Ok(())
    } else {
        Err(format!(
            "RUSTY_PIN: `{version}` is not a pair version such as 0.1.0-dev.abc123def456"
        ))
    }
}

pub fn cache_root() -> Result<PathBuf, String> {
    if let Some(root) = env::var_os("XDG_CACHE_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(root).join("rusty-engine"));
    }
    // Windows sets USERPROFILE rather than HOME; the feed declaration falls
    // back the same way.
    env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| env::var_os("USERPROFILE").filter(|value| !value.is_empty()))
        .map(|home| PathBuf::from(home).join(".cache/rusty-engine"))
        .ok_or_else(|| "RUSTY_CACHE: set HOME or XDG_CACHE_HOME".to_owned())
}

fn pairs_root() -> Result<PathBuf, String> {
    Ok(cache_root()?.join("pairs"))
}

#[derive(Debug, Clone)]
pub struct InstalledPair {
    pub version: String,
    pub root: PathBuf,
}

impl InstalledPair {
    pub fn runtime_pack(&self) -> PathBuf {
        self.root.join("runtime-pack")
    }

    pub fn sdk_feed(&self) -> PathBuf {
        self.root.join("sdk-feed")
    }

    /// The pair's host built with the desktop shell, installed beside the pair
    /// on first use ([`install_desktop_pack`]).
    pub fn desktop_pack(&self) -> PathBuf {
        self.root.join("desktop-pack")
    }

    /// What the Engine builds for a browser page, installed beside the pair
    /// on a product's first `rusty build --web` ([`install_web_pack`]).
    pub fn web_pack(&self) -> PathBuf {
        self.root.join("web-pack")
    }

    /// Whether the pair's source is newer than this `rusty`'s, so the pair
    /// may document options this command lacks. Unknown when either was built
    /// without a source time (a contributor's `cargo build`, or an older pair).
    pub fn is_newer_than_this_cli(&self) -> bool {
        is_newer(
            SOURCE_TIME.and_then(|time| time.parse().ok()),
            self.source_time(),
        )
    }

    /// The commit time its runtime pack records, if it records one.
    fn source_time(&self) -> Option<u64> {
        let bytes = fs::read(self.runtime_pack().join("runtime-manifest.json")).ok()?;
        serde_json::from_slice::<Value>(&bytes).ok()?["sourceTime"].as_u64()
    }
}

/// The commit time (Unix seconds) of the source this `rusty` was built from,
/// stamped by scripts/build-runtime-pack.sh; it matches the pack manifest's
/// `sourceTime`.
const SOURCE_TIME: Option<&str> = option_env!("RUSTY_SOURCE_TIME");

fn is_newer(own: Option<u64>, pair: Option<u64>) -> bool {
    matches!((own, pair), (Some(own), Some(pair)) if pair > own)
}

pub fn installed(version: &str) -> Result<Option<InstalledPair>, String> {
    validate_version(version)?;
    let root = pairs_root()?.join(version);
    Ok(root
        .join("pair-manifest.json")
        .is_file()
        .then(|| InstalledPair {
            version: version.to_owned(),
            root,
        }))
}

pub fn installed_versions() -> Result<Vec<String>, String> {
    let root = pairs_root()?;
    let Ok(entries) = fs::read_dir(&root) else {
        return Ok(Vec::new());
    };
    let mut versions: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("pair-manifest.json").is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    versions.sort();
    Ok(versions)
}

/// The installed pair built from the newest source, by the commit time its
/// runtime pack records.
pub fn newest_installed() -> Result<Option<InstalledPair>, String> {
    let mut pairs = Vec::new();
    for version in installed_versions()? {
        pairs.extend(installed(&version)?);
    }
    Ok(pairs.into_iter().max_by_key(InstalledPair::source_time))
}

fn archive_name(version: &str) -> String {
    format!("rusty-engine-csharp-pair-{version}-{TARGET}.tar.gz")
}

fn release_asset_url(version: &str, asset: &str) -> String {
    format!("{}/download/csharp-sdk-v{version}/{asset}", releases_base())
}

fn desktop_archive_name(version: &str) -> String {
    format!("rusty-engine-desktop-pack-{version}-{TARGET}.tar.xz")
}

/// One web pack serves every platform.
fn web_archive_name(version: &str) -> String {
    format!("rusty-engine-web-pack-{version}.tar.xz")
}

fn chromium_archive_name(version: &str) -> String {
    format!("rusty-engine-chromium-{version}-{TARGET}.tar.xz")
}

/// Where a desktop pack holds Chromium's runtime, when a product chose it.
pub const CHROMIUM_DIRECTORY: &str = "lib/cef";

/// Puts Chromium's runtime into the pair's installed desktop pack, for a
/// product whose window UI it draws, or reports it already there. The caller
/// adds the command that fetches it again to an error.
pub fn install_chromium(pair: &InstalledPair) -> Result<bool, String> {
    install_chromium_from(pair, &releases_base())
}

fn install_chromium_from(pair: &InstalledPair, releases: &str) -> Result<bool, String> {
    let pack = Pack {
        name: "Chromium's runtime",
        archive: chromium_archive_name(&pair.version),
        // The archive holds the files where an installed pair has them.
        archived: Path::new("desktop-pack").join(CHROMIUM_DIRECTORY),
        installed: pair.desktop_pack().join(CHROMIUM_DIRECTORY),
        marker: "",
        unpublished: |pair, _, url| format!("pair {} has none at {url}", pair.version),
    };
    pack.install(pair, releases, |_| Ok(())).map_err(|error| {
        format!(
            "RUSTY_CHROMIUM_MISSING: Chromium draws this product's window UI, and its runtime could not be fetched: {error}"
        )
    })
}

/// A part of a pair published in an archive beside it and installed into the
/// pair when a product first needs it.
struct Pack {
    /// What messages call it.
    name: &'static str,
    archive: String,
    /// The directory in the archive that is installed, and where.
    archived: PathBuf,
    installed: PathBuf,
    /// What an installed one has, within `installed`.
    marker: &'static str,
    /// The error for a release without the archive, given its name and URL.
    unpublished: fn(&InstalledPair, &str, &str) -> String,
}

impl Pack {
    /// Whether it was downloaded; false when it is already installed.
    /// `check` may refuse the extracted directory before it is installed.
    fn install(
        &self,
        pair: &InstalledPair,
        releases: &str,
        check: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<bool, String> {
        let present = || self.installed.join(self.marker).exists();
        if present() {
            return Ok(false);
        }
        let url = format!(
            "{releases}/download/csharp-sdk-v{}/{}",
            pair.version, self.archive
        );
        let incoming = IncomingDirectory::create(&pair.root, "pack")?;
        eprintln!(
            "rusty: downloading {} for Engine pair {}",
            self.name, pair.version
        );
        let archive = download_archive(&url, &self.archive, &incoming.path)?
            .ok_or_else(|| (self.unpublished)(pair, &self.archive, &url))?;
        extract_xz(&archive, &incoming.path)?;
        let extracted = incoming.path.join(&self.archived);
        check(&extracted)?;
        fs::create_dir_all(self.installed.parent().unwrap_or(&pair.root))
            .and_then(|()| fs::rename(&extracted, &self.installed))
            .or_else(|error| {
                // Another install of the same files finished first.
                present().then_some(()).ok_or_else(|| {
                    format!(
                        "RUSTY_CACHE: could not move {} into `{}`: {error}",
                        self.name,
                        self.installed.display()
                    )
                })
            })?;
        Ok(true)
    }
}

/// Downloads a release archive and its `.sha256` into `directory` and checks
/// the one against the other, or reports that the release has no such archive.
fn download_archive(url: &str, name: &str, directory: &Path) -> Result<Option<PathBuf>, String> {
    let archive = directory.join(name);
    if !http_get(
        &format!("{url}.sha256"),
        &directory.join(format!("{name}.sha256")),
    )? || !http_get(url, &archive)?
    {
        return Ok(None);
    }
    verify_checksum(&archive, None)?;
    Ok(Some(archive))
}

/// Decompresses here and has tar unpack the rest: Windows 10's tar opens no xz.
fn extract_xz(archive: &Path, directory: &Path) -> Result<(), String> {
    let failed = |reason: String| {
        format!(
            "RUSTY_PACK_ARCHIVE: could not extract `{}`: {reason}",
            archive.file_name().unwrap_or_default().to_string_lossy()
        )
    };
    let packed = File::open(archive).map_err(|error| failed(error.to_string()))?;
    let mut tar = Command::new("tar")
        .args(["-xf", "-", "-C"])
        .arg(directory)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|error| format!("RUSTY_PREREQUISITE: could not run tar: {error}"))?;
    let mut entries = lzma_rust2::XzReader::new(BufReader::new(packed), true);
    let copied = tar
        .stdin
        .take()
        .map_or(Ok(0), |mut input| io::copy(&mut entries, &mut input));
    let status = tar.wait().map_err(|error| failed(error.to_string()))?;
    match copied {
        // tar closes its input at the last entry, or when it fails.
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(failed(error.to_string())),
        _ if !status.success() => Err(failed(format!("tar exited with {status}"))),
        _ => Ok(()),
    }
}

/// Installs the pair's desktop runtime pack for window mode, or reports the
/// one already installed. It is published beside the pair, and its ABI must
/// be the pair's own.
pub fn install_desktop_pack(pair: &InstalledPair) -> Result<(PathBuf, bool), String> {
    install_desktop_pack_from(pair, &releases_base())
}

fn install_desktop_pack_from(
    pair: &InstalledPair,
    releases: &str,
) -> Result<(PathBuf, bool), String> {
    let archive = desktop_archive_name(&pair.version);
    let pack = Pack {
        name: "the desktop runtime pack",
        archived: archive.trim_end_matches(".tar.xz").into(),
        archive,
        installed: pair.desktop_pack(),
        marker: "runtime-manifest.json",
        unpublished: |pair, name, url| {
            if TARGET.starts_with("osx-") {
                format!(
                    "RUSTY_DESKTOP_NOT_PUBLISHED: pair {} has no {TARGET} desktop runtime pack: macOS builds are made only on request. Use a pair whose release has {name}.",
                    pair.version
                )
            } else {
                format!(
                    "RUSTY_DESKTOP_NOT_PUBLISHED: pair {} has no desktop runtime pack at {url}. Pairs published before the desktop pack have none; move to a newer pair with `rusty update`.",
                    pair.version
                )
            }
        },
    };
    let downloaded = pack.install(pair, releases, |extracted| {
        if runtime_abi(extracted)? == runtime_abi(&pair.runtime_pack())? {
            return Ok(());
        }
        Err(format!(
            "RUSTY_DESKTOP_IDENTITY: the desktop pack `{}` does not have pair {}'s ABI; replace it with the unmodified release archive",
            pack.archive, pair.version
        ))
    })?;
    Ok((pack.installed, downloaded))
}

fn runtime_abi(pack: &Path) -> Result<Value, String> {
    let path = pack.join("runtime-manifest.json");
    let manifest: Value = fs::read(&path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()))
        .map_err(|error| format!("RUSTY_PACK_ARCHIVE: `{}`: {error}", path.display()))?;
    Ok(manifest["runtime"]["abi"].clone())
}

/// Installs the pair's web pack for `rusty build --web`, or reports the one
/// already installed. It is published beside the pair.
pub fn install_web_pack(pair: &InstalledPair) -> Result<(PathBuf, bool), String> {
    install_web_pack_from(pair, &releases_base())
}

fn install_web_pack_from(pair: &InstalledPair, releases: &str) -> Result<(PathBuf, bool), String> {
    let archive = web_archive_name(&pair.version);
    let pack = Pack {
        name: "the web pack",
        archived: archive.trim_end_matches(".tar.xz").into(),
        archive,
        installed: pair.web_pack(),
        marker: WEB_PACK_MANIFEST,
        unpublished: |pair, _, url| {
            format!(
                "RUSTY_WEB_NOT_PUBLISHED: pair {} has no web pack at {url}. Pairs published before the web pack have none; move to a newer pair with `rusty update`.",
                pair.version
            )
        },
    };
    let downloaded = pack.install(pair, releases, |_| Ok(()))?;
    Ok((pack.installed, downloaded))
}

/// What an installed web pack has at its root (`scripts/build-web-pack-archive.sh`).
pub const WEB_PACK_MANIFEST: &str = "web-pack.json";

/// Installs one exact published pair, or reports the one already installed.
pub fn install_version(version: &str) -> Result<(InstalledPair, bool), String> {
    if let Some(pair) = installed(version)? {
        return Ok((pair, false));
    }
    let pairs = pairs_root()?;
    fs::create_dir_all(&pairs).map_err(|error| {
        format!(
            "RUSTY_CACHE: could not create `{}`: {error}",
            pairs.display()
        )
    })?;
    let download = IncomingDirectory::create(&pairs, "download")?;
    let archive = download.path.join(archive_name(version));
    let archive_url = release_asset_url(version, &archive_name(version));
    let checksum = download
        .path
        .join(format!("{}.sha256", archive_name(version)));
    let checksum_url = format!("{archive_url}.sha256");
    eprintln!("rusty: downloading Engine pair {version}");
    if !http_get(&checksum_url, &checksum)? || !http_get(&archive_url, &archive)? {
        // A pair's macOS archive is built only on request, so most pairs are
        // published without one.
        if TARGET.starts_with("osx-") && matches!(release(version), Ok(Some(_))) {
            return Err(format!(
                "RUSTY_INSTALL_NOT_PUBLISHED: pair {version} is published without an {TARGET} archive: macOS builds are made only on request. Use a pair whose release has {}.",
                archive_name(version)
            ));
        }
        return Err(format!(
            "RUSTY_INSTALL_NOT_PUBLISHED: no published pair {version} at {archive_url}. Check the version, or use `rusty update --check` to see the newest pair."
        ));
    }
    let pair = install_archive(&archive, None)?;
    Ok((pair, true))
}

/// Installs a pair archive that sits next to its `.sha256` file. This is the
/// path for archives obtained another way, and the bootstrap's last step.
/// `verified_sha256` is the archive's digest as the caller has just computed
/// it; it is checked against the `.sha256` file instead of hashing the
/// archive again.
pub fn install_archive(
    archive: &Path,
    verified_sha256: Option<&str>,
) -> Result<InstalledPair, String> {
    let name = archive
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            format!(
                "RUSTY_INSTALL_ARCHIVE: `{}` has no file name",
                archive.display()
            )
        })?;
    let version = name
        .strip_prefix("rusty-engine-csharp-pair-")
        .and_then(|rest| rest.strip_suffix(&format!("-{TARGET}.tar.gz")))
        .ok_or_else(|| {
            format!("RUSTY_INSTALL_ARCHIVE: `{name}` is not named rusty-engine-csharp-pair-<version>-{TARGET}.tar.gz")
        })?;
    validate_version(version)?;
    if let Some(pair) = installed(version)? {
        return Ok(pair);
    }
    verify_checksum(archive, verified_sha256)?;

    let pairs = pairs_root()?;
    fs::create_dir_all(&pairs).map_err(|error| {
        format!(
            "RUSTY_CACHE: could not create `{}`: {error}",
            pairs.display()
        )
    })?;
    let incoming = IncomingDirectory::create(&pairs, "extract")?;
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(&incoming.path)
        .status()
        .map_err(|error| format!("RUSTY_PREREQUISITE: could not run tar: {error}"))?;
    if !status.success() {
        return Err(format!(
            "RUSTY_INSTALL_ARCHIVE: tar could not extract `{}` ({status})",
            archive.display()
        ));
    }
    let extracted = incoming.path.join(name.trim_end_matches(".tar.gz"));
    let manifest_path = extracted.join("pair-manifest.json");
    let manifest: Value = fs::read(&manifest_path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()))
        .map_err(|error| {
            format!("RUSTY_INSTALL_ARCHIVE: `{name}` has no readable pair-manifest.json: {error}")
        })?;
    if manifest["package"]["id"] != "Rusty.Engine" || manifest["package"]["version"] != version {
        return Err(format!(
            "RUSTY_INSTALL_ARCHIVE: `{name}` contains package {} {}, not Rusty.Engine {version}; replace it with the unmodified release archive",
            manifest["package"]["id"], manifest["package"]["version"]
        ));
    }
    let destination = pairs.join(version);
    if let Err(error) = fs::rename(&extracted, &destination) {
        // Another install of the same immutable pair finished first.
        if installed(version)?.is_none() {
            return Err(format!(
                "RUSTY_CACHE: could not move the pair into `{}`: {error}",
                destination.display()
            ));
        }
    }
    installed(version)?.ok_or_else(|| {
        format!(
            "RUSTY_CACHE: `{}` is missing after install",
            destination.display()
        )
    })
}

fn verify_checksum(archive: &Path, verified_sha256: Option<&str>) -> Result<(), String> {
    let checksum_path = PathBuf::from(format!("{}.sha256", archive.display()));
    let expected = fs::read_to_string(&checksum_path)
        .map_err(|error| {
            format!(
                "RUSTY_INSTALL_CHECKSUM: could not read `{}`: {error}; keep the archive beside its .sha256 file",
                checksum_path.display()
            )
        })?
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if let Some(verified) = verified_sha256 {
        return if verified.eq_ignore_ascii_case(&expected) {
            Ok(())
        } else {
            Err(format!(
                "RUSTY_INSTALL_CHECKSUM: `{}` was verified as SHA-256 {verified}, but its .sha256 names {expected}; download the pair again",
                archive.display()
            ))
        };
    }
    let mut file = fs::File::open(archive).map_err(|error| {
        format!(
            "RUSTY_INSTALL_ARCHIVE: could not open `{}`: {error}",
            archive.display()
        )
    })?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer).map_err(|error| {
            format!(
                "RUSTY_INSTALL_ARCHIVE: could not read `{}`: {error}",
                archive.display()
            )
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let actual: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "RUSTY_INSTALL_CHECKSUM: `{}` has SHA-256 {actual}, but its .sha256 names {expected}; download the pair again",
            archive.display()
        ))
    }
}

/// A scratch directory under the pairs root, on the same filesystem as the
/// final location so installation ends with one rename. Removed on drop.
struct IncomingDirectory {
    path: PathBuf,
}

impl IncomingDirectory {
    fn create(pairs: &Path, purpose: &str) -> Result<Self, String> {
        let path = pairs.join(format!(".{purpose}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).map_err(|error| {
            format!(
                "RUSTY_CACHE: could not create `{}`: {error}",
                path.display()
            )
        })?;
        Ok(Self { path })
    }
}

impl Drop for IncomingDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Downloads `url` to `destination`. `Ok(false)` means the server answered
/// 404, which for a release asset means it was never published.
fn http_get(url: &str, destination: &Path) -> Result<bool, String> {
    let output = Command::new("curl")
        .args(["--silent", "--show-error", "--location", "--retry", "3"])
        .args(["--write-out", "%{http_code}", "--output"])
        .arg(destination)
        .arg(url)
        .output()
        .map_err(|error| {
            format!(
                "RUSTY_PREREQUISITE: could not run curl, which install and update need: {error}"
            )
        })?;
    let code = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() {
        return Err(format!(
            "RUSTY_NETWORK: could not fetch {url} (curl {}: {}). Installed pairs keep working offline; `rusty status` lists them.",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    match code.as_str() {
        "200" => Ok(true),
        // A file:// mirror (config.json `releases`) has no HTTP status.
        "000" if url.starts_with("file://") => Ok(true),
        "404" => {
            let _ = fs::remove_file(destination);
            Ok(false)
        }
        _ => Err(format!("RUSTY_NETWORK: {url} answered HTTP {code}")),
    }
}

/// A published pair's `pair-release.json`, or `None` for a pair published
/// before release metadata existed.
fn fetch_release_metadata(url: &str) -> Result<Option<Value>, String> {
    let scratch = env::temp_dir().join(format!("rusty-release-{}.json", std::process::id()));
    let found = http_get(url, &scratch);
    let bytes = fs::read(&scratch);
    let _ = fs::remove_file(&scratch);
    if !found? {
        return Ok(None);
    }
    let bytes = bytes.map_err(|error| format!("RUSTY_NETWORK: {url}: {error}"))?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| format!("RUSTY_RELEASE_METADATA: {url} is not JSON: {error}"))
}

pub fn latest_release() -> Result<Value, String> {
    let url = format!("{}/latest/download/{RELEASE_METADATA}", releases_base());
    fetch_release_metadata(&url)?
        .ok_or_else(|| format!("RUSTY_RELEASE_METADATA: no latest published pair at {url}"))
}

pub fn release(version: &str) -> Result<Option<Value>, String> {
    validate_version(version)?;
    fetch_release_metadata(&release_asset_url(version, RELEASE_METADATA))
}

/// Lines describing what changed from `current` to the pair `target`: each
/// intermediate pair's release notes, newest first, then how to see anything
/// the chain cannot reach.
pub fn release_notes_chain(target: &Value, current: &str) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    let mut current_release = target.clone();
    for _ in 0..MAX_NOTES_CHAIN {
        let version = current_release["version"].as_str().unwrap_or("unknown");
        let info = &current_release["releaseInfo"];
        if info.is_null() {
            lines.push(format!(
                "  {version}: published without release information"
            ));
            break;
        }
        lines.push(format!(
            "  {version}: {}",
            info["notes"].as_str().unwrap_or("no notes link")
        ));
        if let Some(diff) = info["apiDiff"].as_str() {
            lines.push(format!("    public API diff: {diff}"));
        }
        let Some(previous) = info["previous"]["version"].as_str() else {
            lines.push("  (no earlier pair is recorded)".to_owned());
            break;
        };
        if previous == current {
            return Ok(lines);
        }
        match release(previous)? {
            Some(next) => current_release = next,
            None => {
                lines.push(format!(
                    "  {previous}: published without release information"
                ));
                break;
            }
        }
    }
    if let Some(compare) = compare_url(current, target) {
        lines.push(format!("  every Engine change since your pin: {compare}"));
    }
    Ok(lines)
}

fn compare_url(current: &str, target: &Value) -> Option<String> {
    let from = current.rsplit('.').next()?;
    if from.len() < 7 || !from.chars().all(|character| character.is_ascii_hexdigit()) {
        return None;
    }
    let to = target["sourceRevision"].as_str()?;
    let repository = releases_base();
    let repository = repository.strip_suffix("/releases")?;
    Some(format!("{repository}/compare/{from}...{to}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROPS: &str = "<Project>\n  <PropertyGroup>\n    <!-- pin -->\n    <RustyEnginePackageVersion>0.1.0-dev.aaaaaaaaaaaa</RustyEnginePackageVersion>\n    <Other>kept</Other>\n  </PropertyGroup>\n</Project>\n";

    #[test]
    fn pin_reads_the_single_literal_version() {
        assert_eq!(
            read_pin(PROPS).unwrap().as_deref(),
            Some("0.1.0-dev.aaaaaaaaaaaa")
        );
        assert_eq!(read_pin("<Project/>").unwrap(), None);
    }

    #[test]
    fn pin_rejects_duplicates_and_msbuild_expressions() {
        let twice = format!("{PROPS}{PROPS}");
        assert!(read_pin(&twice).unwrap_err().contains("more than once"));
        let expression = "<RustyEnginePackageVersion>$(Other)</RustyEnginePackageVersion>";
        assert!(read_pin(expression).unwrap_err().contains("literal"));
    }

    #[test]
    fn the_default_project_resolves_beside_its_props_from_nested_directories() {
        let root = env::temp_dir().join(format!("rusty-default-project-{}", std::process::id()));
        let game = root.join("src/Game");
        let tool = root.join("tools/Tool");
        fs::create_dir_all(&game).unwrap();
        fs::create_dir_all(&tool).unwrap();
        fs::write(game.join("Game.csproj"), "<Project/>").unwrap();
        fs::write(tool.join("Tool.csproj"), "<Project/>").unwrap();
        assert_eq!(default_project(&tool).unwrap(), None);

        // Either separator names the same project, from any directory below.
        for value in ["src/Game/Game.csproj", "src\\Game\\Game.csproj"] {
            fs::write(
                root.join(PIN_FILE),
                format!("<Project><PropertyGroup><{PROJECT_ELEMENT}> {value} </{PROJECT_ELEMENT}></PropertyGroup></Project>"),
            )
            .unwrap();
            for start in [&root, &tool] {
                assert_eq!(
                    default_project(start).unwrap(),
                    Some(root.join("src").join("Game").join("Game.csproj"))
                );
            }
        }

        // A stale default is reported, not replaced by another project.
        fs::remove_file(game.join("Game.csproj")).unwrap();
        let error = default_project(&tool).unwrap_err();
        assert!(
            error.contains("RUSTY_PROJECT") && error.contains("--project"),
            "{error}"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn pin_write_replaces_only_the_version() {
        let root = env::temp_dir().join(format!("rusty-pin-write-{}", std::process::id()));
        let nested = root.join("src/Game");
        fs::create_dir_all(&nested).unwrap();
        fs::write(root.join(PIN_FILE), PROPS).unwrap();

        let pin = Pin::find(&nested).unwrap().expect("pin above the project");
        assert_eq!(pin.file, root.join(PIN_FILE));
        pin.write("0.1.0-dev.bbbbbbbbbbbb").unwrap();

        let rewritten = fs::read_to_string(root.join(PIN_FILE)).unwrap();
        assert_eq!(
            rewritten,
            PROPS.replace("0.1.0-dev.aaaaaaaaaaaa", "0.1.0-dev.bbbbbbbbbbbb")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shape_flags_a_missing_feed_and_minimum_references() {
        let root = env::temp_dir().join(format!("rusty-shape-{}", std::process::id()));
        fs::create_dir_all(root.join("src/Game")).unwrap();
        fs::write(root.join(PIN_FILE), PROPS).unwrap();
        fs::write(
            root.join("src/Game/Game.csproj"),
            r#"<PackageReference Include="Rusty.Engine" Version="$(RustyEnginePackageVersion)" />"#,
        )
        .unwrap();
        let pin = Pin::find(&root).unwrap().unwrap();
        let problems = shape_problems(&pin, None).unwrap().problems;
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("RestoreAdditionalProjectSources"));
        assert!(problems[1].contains("minimum"));

        fs::write(
            root.join(PIN_FILE),
            PROPS.replace(
                "    <Other>kept</Other>\n",
                &format!("{FEED_DECLARATION}\n  <PropertyGroup>\n"),
            ),
        )
        .unwrap();
        fs::write(
            root.join("src/Game/Game.csproj"),
            r#"<PackageReference Include="Rusty.Engine" Version="[$(RustyEnginePackageVersion)]">"#,
        )
        .unwrap();
        assert!(shape_problems(&pin, None).unwrap().problems.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reference_versions_are_found_in_every_ordinary_form() {
        let cases = [
            (r#"<PackageReference Include="Rusty.Engine" Version="$(V)" />"#, vec!["$(V)"]),
            (r#"<PackageReference Version="$(V)" Include="Rusty.Engine" />"#, vec!["$(V)"]),
            (r#"<PackageReference Include='Rusty.Engine' Version='[$(V)]'/>"#, vec!["[$(V)]"]),
            (
                "<PackageReference Include=\"Rusty.Engine\">\n  <Version>$(V)</Version>\n</PackageReference>",
                vec!["$(V)"],
            ),
            (
                "<PackageReference\n    Include=\"Rusty.Engine\"\n    ExcludeAssets=\"x\"\n    Version=\"$(V)\">\n</PackageReference>",
                vec!["$(V)"],
            ),
            (r#"<PackageReference Update="Rusty.Engine" Version="$(V)" />"#, vec!["$(V)"]),
            (r#"<PackageVersion Include="Rusty.Engine" Version="$(V)" />"#, vec!["$(V)"]),
            (r#"<PackageReference Include="Rusty.Engine.Tools" Version="$(V)" />"#, vec![]),
            (r#"<PackageReference Include="Other" Version="$(V)" /><Version>1</Version>"#, vec![]),
        ];
        for (text, expected) in cases {
            assert_eq!(rusty_engine_reference_versions(text), expected, "{text}");
        }
    }

    #[test]
    fn a_selected_project_is_checked_with_its_references_only() {
        let root = env::temp_dir().join(format!("rusty-scope-{}", std::process::id()));
        for directory in ["src/App", "src/Lib", "legacy/Old"] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        fs::write(
            root.join(PIN_FILE),
            PROPS.replace(
                "    <Other>kept</Other>\n",
                &format!("{FEED_DECLARATION}\n  <PropertyGroup>\n"),
            ),
        )
        .unwrap();
        let exact = r#"<PackageReference Include="Rusty.Engine" Version="[$(RustyEnginePackageVersion)]" />"#;
        let minimum =
            r#"<PackageReference Include="Rusty.Engine" Version="$(RustyEnginePackageVersion)" />"#;
        fs::write(
            root.join("src/App/App.csproj"),
            format!(
                r#"<Project>{exact}<ProjectReference Include="..\Lib\Lib.csproj" /></Project>"#
            ),
        )
        .unwrap();
        fs::write(
            root.join("src/Lib/Lib.csproj"),
            format!("<Project>{exact}</Project>"),
        )
        .unwrap();
        fs::write(
            root.join("legacy/Old/Old.csproj"),
            format!("<Project>{minimum}</Project>"),
        )
        .unwrap();
        let pin = Pin::find(&root).unwrap().unwrap();
        let app = root.join("src/App/App.csproj");

        assert!(shape_problems(&pin, Some(&app))
            .unwrap()
            .problems
            .is_empty());
        assert_eq!(
            shape_problems(&pin, None).unwrap().problems.len(),
            1,
            "repository scan sees legacy"
        );

        fs::write(
            root.join("src/Lib/Lib.csproj"),
            format!("<Project>{minimum}</Project>"),
        )
        .unwrap();
        let problems = shape_problems(&pin, Some(&app)).unwrap().problems;
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("Lib.csproj"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_project_with_its_own_version_is_a_note_not_a_problem() {
        let root = env::temp_dir().join(format!("rusty-own-{}", std::process::id()));
        fs::create_dir_all(root.join("legacy/Old")).unwrap();
        fs::write(
            root.join(PIN_FILE),
            PROPS.replace(
                "    <Other>kept</Other>\n",
                &format!("{FEED_DECLARATION}\n  <PropertyGroup>\n"),
            ),
        )
        .unwrap();
        fs::write(
            root.join("legacy/Old/Old.csproj"),
            r#"<Project><PropertyGroup><OldVersion>0.1.0-dev.old</OldVersion></PropertyGroup><PackageReference Include="Rusty.Engine" Version="$(OldVersion)" /></Project>"#,
        )
        .unwrap();
        let pin = Pin::find(&root).unwrap().unwrap();
        let shape = shape_problems(&pin, None).unwrap();
        assert!(shape.problems.is_empty(), "{:?}", shape.problems);
        assert_eq!(shape.notes.len(), 1);
        assert!(shape.notes[0].contains("outside the repository pin"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_pair_reads_its_source_time_from_its_runtime_pack() {
        let root = env::temp_dir().join(format!("rusty-source-time-{}", std::process::id()));
        let pair = InstalledPair {
            version: "0.1.0-dev.aaaaaaaaaaaa".to_owned(),
            root: root.clone(),
        };
        assert_eq!(pair.source_time(), None);
        fs::create_dir_all(pair.runtime_pack()).unwrap();
        fs::write(
            pair.runtime_pack().join("runtime-manifest.json"),
            r#"{"sourceRevision": "a", "sourceTime": 1792996168}"#,
        )
        .unwrap();
        assert_eq!(pair.source_time(), Some(1_792_996_168));
        // A pair from before the time was recorded has none.
        fs::write(
            pair.runtime_pack().join("runtime-manifest.json"),
            r#"{"sourceRevision": "a"}"#,
        )
        .unwrap();
        assert_eq!(pair.source_time(), None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_a_known_later_source_time_is_newer() {
        assert!(is_newer(Some(100), Some(101)));
        assert!(!is_newer(Some(101), Some(100)));
        assert!(!is_newer(Some(100), Some(100)));
        assert!(!is_newer(None, Some(100)));
        assert!(!is_newer(Some(100), None));
    }

    #[test]
    fn versions_are_single_path_segments() {
        assert!(validate_version("0.1.0-dev.abc123def456").is_ok());
        assert!(validate_version("0.1.0-dev.playtest-20260928c").is_ok());
        for bad in ["", "../x", "a/b", ".hidden", "1 2"] {
            assert!(validate_version(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn compare_link_uses_the_pinned_revision_suffix() {
        let target = serde_json::json!({ "sourceRevision": "f".repeat(40) });
        assert_eq!(
            compare_url("0.1.0-dev.abc123def456", &target).as_deref(),
            Some(&*format!(
                "https://github.com/FuzzySlipper/rusty-engine/compare/abc123def456...{}",
                "f".repeat(40)
            ))
        );
        assert_eq!(compare_url("0.1.0-dev.playtest-20260928c", &target), None);
    }

    #[test]
    fn an_archive_is_hashed_unless_the_caller_gives_the_digest_it_computed() {
        let base = env::temp_dir().join(format!("rusty-checksum-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let archive = base.join("pair.tar.gz");
        let published = format!("{:x}", Sha256::digest(b"published"));
        fs::write(
            base.join("pair.tar.gz.sha256"),
            format!("{published}  pair.tar.gz\n"),
        )
        .unwrap();
        fs::write(&archive, b"tampered").unwrap();
        // A standalone --archive hashes the archive and refuses changed bytes.
        let error = verify_checksum(&archive, None).unwrap_err();
        assert!(error.starts_with("RUSTY_INSTALL_CHECKSUM"), "{error}");
        // The bootstrap's digest is compared with the .sha256; the archive
        // itself is not read again.
        fs::remove_file(&archive).unwrap();
        verify_checksum(&archive, Some(&published.to_ascii_uppercase())).unwrap();
        let error = verify_checksum(&archive, Some(&"0".repeat(64))).unwrap_err();
        assert!(error.starts_with("RUSTY_INSTALL_CHECKSUM"), "{error}");
        fs::remove_dir_all(base).unwrap();
    }

    fn write_checksum(archive: &Path) {
        let digest = format!("{:x}", Sha256::digest(fs::read(archive).unwrap()));
        let name = archive.file_name().unwrap().to_str().unwrap();
        fs::write(
            archive.with_file_name(format!("{name}.sha256")),
            format!("{digest}  {name}\n"),
        )
        .unwrap();
    }

    /// A pair in a temporary cache, and a release directory beside it that
    /// publishes a desktop pack with the given ABI fingerprint.
    fn desktop_fixture(label: &str, pack_fingerprint: &str) -> (PathBuf, InstalledPair, String) {
        let version = "0.1.0-dev.abc123def456";
        let base = env::temp_dir().join(format!("rusty-desktop-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let manifest = |fingerprint: &str| {
            serde_json::json!({"runtime": {"abi": {"fingerprint": fingerprint}}}).to_string()
        };
        let pair = InstalledPair {
            version: version.to_owned(),
            root: base.join("cache/pairs").join(version),
        };
        fs::create_dir_all(pair.runtime_pack()).unwrap();
        fs::write(
            pair.runtime_pack().join("runtime-manifest.json"),
            manifest("aa"),
        )
        .unwrap();
        let name = desktop_archive_name(version);
        let stem = name.trim_end_matches(".tar.xz");
        let staged = base.join("stage").join(stem);
        fs::create_dir_all(staged.join("bin")).unwrap();
        fs::write(
            staged.join("runtime-manifest.json"),
            manifest(pack_fingerprint),
        )
        .unwrap();
        let release = base.join(format!("releases/download/csharp-sdk-v{version}"));
        fs::create_dir_all(&release).unwrap();
        assert!(Command::new("tar")
            .arg("-cJf")
            .arg(release.join(&name))
            .arg("-C")
            .arg(base.join("stage"))
            .arg(stem)
            .status()
            .unwrap()
            .success());
        write_checksum(&release.join(&name));
        let releases = format!("file://{}", base.join("releases").display());
        (base, pair, releases)
    }

    #[test]
    fn the_desktop_pack_installs_beside_its_pair_once() {
        let (base, pair, releases) = desktop_fixture("installs", "aa");
        let (pack, fetched) = install_desktop_pack_from(&pair, &releases).unwrap();
        assert!(fetched);
        assert_eq!(pack, pair.desktop_pack());
        assert!(!pack.join(CHROMIUM_DIRECTORY).exists());
        // The next window run uses it without downloading.
        assert_eq!(
            install_desktop_pack_from(&pair, &releases).unwrap(),
            (pack, false)
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn chromium_joins_an_installed_desktop_pack_once() {
        let (base, pair, releases) = desktop_fixture("chromium", "aa");
        let (pack, _) = install_desktop_pack_from(&pair, &releases).unwrap();
        let error = install_chromium_from(&pair, &releases).unwrap_err();
        assert!(error.contains("RUSTY_CHROMIUM_MISSING"), "{error}");

        let staged = base.join("stage/desktop-pack").join(CHROMIUM_DIRECTORY);
        fs::create_dir_all(&staged).unwrap();
        fs::write(staged.join("libcef.so"), b"cef").unwrap();
        let archive = base.join(format!(
            "releases/download/csharp-sdk-v{}/{}",
            pair.version,
            chromium_archive_name(&pair.version)
        ));
        assert!(Command::new("tar")
            .arg("-cJf")
            .arg(&archive)
            .arg("-C")
            .arg(base.join("stage"))
            .arg("desktop-pack")
            .status()
            .unwrap()
            .success());
        let checksum =
            archive.with_file_name(format!("{}.sha256", chromium_archive_name(&pair.version)));
        fs::write(&checksum, format!("{}  chromium\n", "0".repeat(64))).unwrap();
        let error = install_chromium_from(&pair, &releases).unwrap_err();
        assert!(error.contains("RUSTY_INSTALL_CHECKSUM"), "{error}");
        assert!(!pack.join(CHROMIUM_DIRECTORY).exists());

        write_checksum(&archive);
        assert!(install_chromium_from(&pair, &releases).unwrap());
        assert!(pack.join(CHROMIUM_DIRECTORY).join("libcef.so").is_file());
        assert!(pack.join("runtime-manifest.json").is_file());
        // The next run uses it without downloading.
        assert!(!install_chromium_from(&pair, &releases).unwrap());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn the_web_pack_installs_beside_its_pair_once() {
        let version = "0.1.0-dev.abc123def456";
        let base = env::temp_dir().join(format!("rusty-web-pack-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let pair = InstalledPair {
            version: version.to_owned(),
            root: base.join("cache/pairs").join(version),
        };
        fs::create_dir_all(&pair.root).unwrap();
        let releases = format!("file://{}", base.join("releases").display());
        let name = web_archive_name(version);
        let stem = name.trim_end_matches(".tar.xz");
        let staged = base.join("stage").join(stem);
        fs::create_dir_all(staged.join("lib")).unwrap();
        fs::write(staged.join(WEB_PACK_MANIFEST), b"{}").unwrap();
        let release = base.join(format!("releases/download/csharp-sdk-v{version}"));
        fs::create_dir_all(&release).unwrap();
        assert!(Command::new("tar")
            .arg("-cJf")
            .arg(release.join(&name))
            .arg("-C")
            .arg(base.join("stage"))
            .arg(stem)
            .status()
            .unwrap()
            .success());
        write_checksum(&release.join(&name));
        let (pack, fetched) = install_web_pack_from(&pair, &releases).unwrap();
        assert!(fetched);
        assert_eq!(pack, pair.web_pack());
        assert!(pack.join("lib").is_dir());
        // The next page uses it without downloading.
        assert_eq!(
            install_web_pack_from(&pair, &releases).unwrap(),
            (pack, false)
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_desktop_pack_with_another_abi_is_refused() {
        let (base, pair, releases) = desktop_fixture("abi", "bb");
        let error = install_desktop_pack_from(&pair, &releases).unwrap_err();
        assert!(error.starts_with("RUSTY_DESKTOP_IDENTITY"), "{error}");
        assert!(!pair.desktop_pack().exists());
        fs::remove_dir_all(base).unwrap();
    }
}
