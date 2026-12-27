//! What `rusty dev` watches, and whether a change restages the product,
//! reloads in place or needs nothing.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use product_container::{Exclusion, EXCLUDE_FILE};
use serde_json::Value;

use crate::absolute;

pub const WATCH_PATHS_PROPERTY: &str = "RustyEngineWatchPaths";
pub const UI_SOURCE_ROOT_PROPERTY: &str = "RustyEngineProductUiSourceRoot";
pub const UI_ROOT_PROPERTY: &str = "RustyEngineProductUiRoot";
pub const CONTENT_ROOT_PROPERTY: &str = "RustyEngineProductContentRoot";
pub const CONTENT_BUNDLE_ITEM: &str = "RustyEngineContentBundle";

const IGNORED_WATCH_DIRECTORY_NAMES: &[&str] = &[
    ".git",
    ".idea",
    ".runtime",
    ".vs",
    ".vscode",
    "bin",
    "dist",
    "generated",
    "node_modules",
    "obj",
    "target",
];

/// How one batch of watched changes is handled.
#[derive(Debug, Default, PartialEq)]
pub struct Routing {
    /// Files whose bytes the staged Product already holds: no restage and no
    /// reload. The content source service writes both, and a product's build
    /// may write a file into its own sources again as it was.
    pub quiet: Vec<PathBuf>,
    /// The rest, which need a restage.
    pub changed: Vec<PathBuf>,
    /// Content-relative paths of the live loose content among them.
    pub live: Vec<String>,
    /// Whether UI or bundle files are among them.
    pub assets: bool,
    /// Whether all of them reload in place: UI, bundles and live content.
    pub assets_only: bool,
}

/// Changed files with the bytes a stage found in them.
pub type Bytes = BTreeMap<PathBuf, Vec<u8>>;

pub fn read_all(paths: &[PathBuf]) -> Bytes {
    let read = |path: &PathBuf| Some((path.clone(), fs::read(path).ok()?));
    paths.iter().filter_map(read).collect()
}

/// Routes watched changes. A file in `unrouted` was staged by an earlier
/// asset stage without its reload, so it is quiet only with the bytes of
/// `reloaded`, the files of the last reload. A file a bundle excludes is
/// neither: it is not staged, so it needs nothing.
pub fn route(
    changed: Vec<PathBuf>,
    unrouted: &BTreeSet<PathBuf>,
    reloaded: &Bytes,
    content: &ContentRoots,
    staged: &Path,
    asset_roots: &[PathBuf],
) -> Routing {
    let as_reloaded = |path: &PathBuf| {
        let bytes = reloaded.get(path);
        bytes.is_some_and(|bytes| fs::read(path).is_ok_and(|now| now == *bytes))
    };
    let (quiet, changed): (Vec<_>, Vec<_>) = changed
        .into_iter()
        .filter(|path| !content.excluded(path))
        .partition(|path| {
            as_reloaded(path) || !unrouted.contains(path) && content.already_staged(path, staged)
        });
    let under_asset_root = |path: &PathBuf| asset_roots.iter().any(|root| path.starts_with(root));
    let live = changed
        .iter()
        .filter(|path| !under_asset_root(path))
        .filter_map(|path| content.live(path))
        .collect();
    let assets = changed.iter().any(under_asset_root);
    let assets_only = changed
        .iter()
        .all(|path| under_asset_root(path) || content.live(path).is_some());
    Routing {
        quiet,
        changed,
        live,
        assets,
        assets_only,
    }
}

/// `path` with `.` and `..` resolved without touching the file system, as
/// MSBuild's `GetFullPath` spells the watched paths: a content root declared
/// as `$(MSBuildProjectDirectory)/../../content` must match them.
fn lexical(path: &Path) -> PathBuf {
    let mut resolved = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                resolved.pop();
            }
            part => resolved.push(part),
        }
    }
    resolved
}

/// The source content root, the loose content the product declared live
/// (`RustyEngineLiveContent`, staged as the manifest's `content.live`): files
/// and directories it reloads in place, and each bundle root's
/// `.rusty-exclude`: files staging leaves out.
#[derive(Debug, Default)]
pub struct ContentRoots {
    root: Option<PathBuf>,
    live: Vec<PathBuf>,
    excluded: Vec<(PathBuf, Exclusion)>,
}

impl ContentRoots {
    pub fn read(project: &Path, result: &Value, staged: &Path) -> Result<Self, String> {
        let Some(root) = result["Properties"][CONTENT_ROOT_PROPERTY]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| lexical(&project.parent().unwrap_or(project).join(value)))
        else {
            return Ok(Self::default());
        };
        let manifest = fs::read(staged.join("product.json")).map_err(|error| {
            format!("RUSTY_DEV_STAGE: the staged product.json could not be read: {error}")
        })?;
        let manifest: Value = serde_json::from_slice(&manifest).map_err(|error| {
            format!("RUSTY_DEV_STAGE: the staged product.json is not JSON: {error}")
        })?;
        let live = manifest["content"]["live"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|path| lexical(&root.join(path)))
            .collect();
        let excluded = bundle_roots(&root, result)?
            .into_iter()
            .map(|bundle| {
                let exclusion = Exclusion::read(&bundle).map_err(|error| {
                    format!("RUSTY_DEV_STAGE: a bundle exclusion could not be read: {error}")
                })?;
                Ok((bundle, exclusion))
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            root: Some(root),
            live,
            excluded,
        })
    }

    /// Whether a bundle's `.rusty-exclude` leaves this file out of staging.
    /// The declaration itself is not: an edit to it restages the bundle.
    fn excluded(&self, path: &Path) -> bool {
        self.excluded.iter().any(|(root, exclusion)| {
            path.strip_prefix(root).ok().is_some_and(|relative| {
                relative
                    .components()
                    .map(|part| part.as_os_str().to_str())
                    .collect::<Option<Vec<_>>>()
                    .map(|parts| parts.join("/"))
                    .is_some_and(|relative| {
                        relative != EXCLUDE_FILE && exclusion.excludes(&relative)
                    })
            })
        })
    }

    /// Reads each bundle's `.rusty-exclude` again after an asset stage, which
    /// applied the declarations as they now stand.
    pub fn reread_exclusions(&mut self) -> Result<(), String> {
        for (root, exclusion) in &mut self.excluded {
            *exclusion = Exclusion::read(root).map_err(|error| {
                format!("RUSTY_DEV_STAGE: a bundle exclusion could not be read: {error}")
            })?;
        }
        Ok(())
    }

    /// `path` relative to the content root, `/`-separated.
    fn relative(&self, path: &Path) -> Option<String> {
        let relative = path.strip_prefix(self.root.as_ref()?).ok()?;
        let parts = relative
            .components()
            .map(|part| part.as_os_str().to_str())
            .collect::<Option<Vec<_>>>()?;
        Some(parts.join("/"))
    }

    /// Whether the staged Product already holds this content file's bytes.
    fn already_staged(&self, path: &Path, staged: &Path) -> bool {
        let Some(relative) = self.relative(path) else {
            return false;
        };
        match (
            fs::read(path),
            fs::read(staged.join("content").join(relative)),
        ) {
            (Ok(source), Ok(staged)) => source == staged,
            _ => false,
        }
    }

    /// The content-relative path of an existing file declared live. A
    /// deleted file is not: the product's snapshot would still name it.
    fn live(&self, path: &Path) -> Option<String> {
        if !self.live.iter().any(|live| path.starts_with(live)) || !path.is_file() {
            return None;
        }
        self.relative(path)
    }
}

pub fn asset_roots(project: &Path, result: &Value) -> Result<Vec<PathBuf>, String> {
    let project_directory = project.parent().unwrap_or(project);
    let path = |name: &str| -> Option<PathBuf> {
        result["Properties"][name]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| lexical(&project_directory.join(value)))
    };
    let mut roots: Vec<PathBuf> = [UI_SOURCE_ROOT_PROPERTY, UI_ROOT_PROPERTY]
        .into_iter()
        .filter_map(path)
        .collect();
    if let Some(content_root) = path(CONTENT_ROOT_PROPERTY) {
        roots.extend(bundle_roots(&content_root, result)?);
    }
    Ok(roots)
}

/// Each declared content bundle's source root.
fn bundle_roots(content_root: &Path, result: &Value) -> Result<Vec<PathBuf>, String> {
    let bundles = result["Items"][CONTENT_BUNDLE_ITEM].as_array();
    bundles
        .into_iter()
        .flatten()
        .map(|bundle| {
            let root = bundle["Root"]
                .as_str()
                .filter(|root| !root.is_empty())
                .or_else(|| bundle["Identity"].as_str())
                .ok_or("RUSTY_DEV_MSBUILD: content bundle item has no identity")?;
            Ok(lexical(&content_root.join(root)))
        })
        .collect()
}

pub fn parse_watch_paths(value: &str) -> Result<Vec<PathBuf>, String> {
    let paths = value
        .split(';')
        .filter(|value| !value.trim().is_empty())
        .map(|value| absolute(Path::new(value.trim())).map(|path| lexical(&path)))
        .collect::<Result<Vec<_>, _>>()?;
    if paths.is_empty() {
        return Err(format!("RUSTY_DEV_WATCH_DECLARATION: SDK property {WATCH_PATHS_PROPERTY} was empty; declare the C#/UI/content inputs in the product project"));
    }
    for path in &paths {
        if !path.exists() {
            return Err(format!(
                "RUSTY_DEV_WATCH_DECLARATION: declared watch path `{}` does not exist",
                path.display()
            ));
        }
    }
    Ok(paths)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSnapshot(BTreeMap<PathBuf, FileStamp>);
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    bytes: u64,
}

impl FileSnapshot {
    pub fn capture(paths: &[PathBuf]) -> Result<Self, String> {
        let mut files = BTreeMap::new();
        for path in paths {
            capture_path(path, &mut files)?;
        }
        Ok(Self(files))
    }

    /// Files added, removed or changed between this snapshot and `next`.
    pub fn changed_paths(&self, next: &Self) -> Vec<PathBuf> {
        let removed_or_changed = self
            .0
            .iter()
            .filter(|(path, stamp)| next.0.get(*path) != Some(stamp))
            .map(|(path, _)| path.clone());
        let added = next
            .0
            .keys()
            .filter(|path| !self.0.contains_key(*path))
            .cloned();
        removed_or_changed.chain(added).collect()
    }
}

/// Records an observed source state before trying to stage it. If staging is
/// broken, the watcher retains the known-good runtime but does not rebuild the
/// identical broken state every polling interval; a subsequent edit differs
/// and is admitted as the next restage attempt.
pub fn record_observed_snapshot(current: &mut FileSnapshot, observed: FileSnapshot) -> bool {
    if *current == observed {
        return false;
    }
    *current = observed;
    true
}

fn capture_path(path: &Path, files: &mut BTreeMap<PathBuf, FileStamp>) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        format!(
            "RUSTY_DEV_WATCH: could not inspect `{}`: {error}",
            path.display()
        )
    })?;
    if metadata.is_file() {
        files.insert(
            path.to_owned(),
            FileStamp {
                modified: metadata.modified().ok(),
                bytes: metadata.len(),
            },
        );
    } else if metadata.is_dir() {
        for entry in fs::read_dir(path).map_err(|error| {
            format!(
                "RUSTY_DEV_WATCH: could not read `{}`: {error}",
                path.display()
            )
        })? {
            let entry = entry.map_err(|error| {
                format!(
                    "RUSTY_DEV_WATCH: could not enumerate `{}`: {error}",
                    path.display()
                )
            })?;
            let child = entry.path();
            if ignored_watch_directory(&child) {
                continue;
            }
            // The listing's own metadata: Windows has it from the directory
            // read, so a share is not asked again for every file.
            match entry.metadata() {
                Ok(metadata) if metadata.is_file() => {
                    files.insert(
                        child,
                        FileStamp {
                            modified: metadata.modified().ok(),
                            bytes: metadata.len(),
                        },
                    );
                }
                _ => capture_path(&child, files)?,
            }
        }
    }
    Ok(())
}

fn ignored_watch_directory(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| IGNORED_WATCH_DIRECTORY_NAMES.contains(&name))
}

#[cfg(test)]
mod tests {
    use std::env;

    use super::*;

    #[test]
    fn observed_broken_snapshot_is_recorded_until_a_later_edit_changes_it() {
        let path = PathBuf::from("/workspace/Product/Program.cs");
        let snapshot = |bytes| {
            FileSnapshot(BTreeMap::from([(
                path.clone(),
                FileStamp {
                    modified: None,
                    bytes,
                },
            )]))
        };
        let mut recorded = snapshot(10);
        let broken = snapshot(20);

        assert!(record_observed_snapshot(&mut recorded, broken.clone()));
        assert_eq!(recorded, broken);
        assert!(
            !record_observed_snapshot(&mut recorded, broken),
            "the unchanged broken state must not restage again"
        );
        assert!(
            record_observed_snapshot(&mut recorded, snapshot(30)),
            "a correcting source edit gets a fresh restage attempt"
        );
    }

    /// The documented layout: the project in src/Game, the content root
    /// declared as `$(MSBuildProjectDirectory)/../../content`, the live
    /// declaration staged in product.json.
    fn live_content_layout(name: &str) -> (PathBuf, PathBuf, PathBuf, ContentRoots) {
        let base = env::temp_dir().join(format!("rusty-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let project = base.join("src/Game/Game.csproj");
        let content = base.join("content");
        let staged = base.join("src/Game/obj/Rusty.Engine/Product");
        fs::create_dir_all(content.join("tuning")).unwrap();
        fs::create_dir_all(staged.join("content/tuning")).unwrap();
        for (path, source, copy) in [
            ("tuning/a.json", "{\"a\":1}", "{\"a\":1}"),
            ("tuning/b.json", "{\"b\":2}", "{\"b\":1}"),
            ("rules.json", "[]", "[]"),
        ] {
            fs::write(content.join(path), source).unwrap();
            fs::write(staged.join("content").join(path), copy).unwrap();
        }
        fs::write(
            staged.join("product.json"),
            r#"{"content":{"root":"content","ui":[],"live":["tuning"]}}"#,
        )
        .unwrap();
        let declared = format!("{}/../../content", base.join("src/Game").display());
        let roots = ContentRoots::read(
            &project,
            &serde_json::json!({ "Properties": { "RustyEngineProductContentRoot": declared } }),
            &staged,
        )
        .unwrap();
        (base, content, staged, roots)
    }

    #[test]
    fn live_content_and_already_staged_files_route_by_content_path() {
        let (base, content, staged, roots) = live_content_layout("live-content");
        assert_eq!(roots.root.as_deref(), Some(content.as_path()));
        assert!(roots.already_staged(&content.join("tuning/a.json"), &staged));
        assert!(!roots.already_staged(&content.join("tuning/b.json"), &staged));
        assert!(!roots.already_staged(&content.join("tuning/new.json"), &staged));
        assert!(!roots.already_staged(&base.join("src/Game/Product.cs"), &staged));
        assert_eq!(
            roots.live(&content.join("tuning/b.json")).as_deref(),
            Some("tuning/b.json")
        );
        assert_eq!(roots.live(&content.join("rules.json")), None);
        assert_eq!(roots.live(&content.join("tuning/deleted.json")), None);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn files_an_asset_stage_copied_before_their_routing_are_never_quiet() {
        let (base, content, staged, roots) = live_content_layout("unrouted-content");
        let (a, rules) = (content.join("tuning/a.json"), content.join("rules.json"));
        // A content source save: staged already, nothing to do.
        let quiet = route(
            vec![a.clone(), rules.clone()],
            &BTreeSet::new(),
            &Bytes::new(),
            &roots,
            &staged,
            &[],
        );
        assert_eq!(quiet.quiet, [a.clone(), rules.clone()]);
        assert!(quiet.changed.is_empty());
        // The same bytes, copied by a stage that ran while they were edited:
        // the live file reloads and the undeclared one replaces the runtime.
        let unrouted = BTreeSet::from([a.clone(), rules.clone()]);
        let routed = route(
            vec![a.clone(), rules.clone()],
            &unrouted,
            &Bytes::new(),
            &roots,
            &staged,
            &[],
        );
        assert!(routed.quiet.is_empty());
        assert_eq!(routed.live, ["tuning/a.json"]);
        assert!(
            !routed.assets_only,
            "undeclared loose content replaces the runtime"
        );
        let live_only = route(
            vec![a.clone()],
            &unrouted,
            &Bytes::new(),
            &roots,
            &staged,
            &[],
        );
        assert!(live_only.assets_only && !live_only.assets);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_file_a_build_writes_again_as_it_was_reloads_once() {
        // #12866: a product's build copied the pair's UI types into its watched
        // sources each time, so the page reloaded every second, without end.
        let (base, _, staged, roots) = live_content_layout("written-again");
        let types = base.join("ui/engine-types.d.ts");
        fs::create_dir_all(types.parent().unwrap()).unwrap();
        fs::write(&types, "types").unwrap();
        let asset_roots = [base.join("ui")];
        // The stage that reloaded it wrote it again while it ran.
        let unrouted = BTreeSet::from([types.clone()]);
        let changed = || vec![types.clone()];
        let first = route(
            changed(),
            &unrouted,
            &Bytes::new(),
            &roots,
            &staged,
            &asset_roots,
        );
        assert!(first.assets && first.quiet.is_empty());
        let reloaded = read_all(&first.changed);
        fs::write(&types, "types").unwrap();
        let again = route(
            changed(),
            &unrouted,
            &reloaded,
            &roots,
            &staged,
            &asset_roots,
        );
        assert!(again.changed.is_empty());
        assert_eq!(again.quiet, changed());
        fs::write(&types, "types of another pair").unwrap();
        let edited = route(
            changed(),
            &unrouted,
            &reloaded,
            &roots,
            &staged,
            &asset_roots,
        );
        assert_eq!(edited.changed, changed());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn watch_paths_through_dots_route_like_the_content_root() {
        // #9886: a content root watched as written, through `..`, never
        // matched the resolved content root, so every change replaced the
        // runtime.
        let (base, content, staged, roots) = live_content_layout("dotted-watch");
        let declared = format!("{}/../../content", base.join("src/Game").display());
        let watches = parse_watch_paths(&declared).unwrap();
        assert_eq!(watches, std::slice::from_ref(&content));
        let before = FileSnapshot::capture(&watches).unwrap();
        fs::write(content.join("tuning/b.json"), "{\"b\":22}").unwrap();
        fs::write(content.join("rules.json"), "[ ]").unwrap();
        fs::write(staged.join("content/rules.json"), "[ ]").unwrap();
        let changed = before.changed_paths(&FileSnapshot::capture(&watches).unwrap());
        let routed = route(
            changed,
            &BTreeSet::new(),
            &Bytes::new(),
            &roots,
            &staged,
            &[],
        );
        assert_eq!(routed.quiet, [content.join("rules.json")]);
        assert_eq!(routed.live, ["tuning/b.json"]);
        assert!(routed.assets_only, "the live edit reloads in place");
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn files_a_bundle_excludes_need_no_restage_while_its_other_files_do() {
        let base = env::temp_dir().join(format!("rusty-bundle-exclude-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let content = base.join("content");
        let staged = base.join("src/Game/obj/Rusty.Engine/Product");
        let module = content.join("modules/art");
        fs::create_dir_all(module.join("source")).unwrap();
        fs::create_dir_all(module.join("sprites")).unwrap();
        fs::create_dir_all(staged.join("content/modules/art/sprites")).unwrap();
        fs::write(module.join(".rusty-exclude"), "source/**\n").unwrap();
        fs::write(module.join("source/x.png"), "painting").unwrap();
        fs::write(module.join("sprites/y.png"), "sprite").unwrap();
        fs::write(staged.join("content/modules/art/sprites/y.png"), "sprite").unwrap();
        fs::write(
            staged.join("product.json"),
            r#"{"content":{"root":"content"}}"#,
        )
        .unwrap();
        let result = serde_json::json!({
            "Properties": { "RustyEngineProductContentRoot": content.to_str().unwrap() },
            "Items": { "RustyEngineContentBundle": [{ "Identity": "art", "Root": "modules/art" }] },
        });
        let project = base.join("src/Game/Game.csproj");
        let roots = ContentRoots::read(&project, &result, &staged).unwrap();
        let asset_roots = asset_roots(&project, &result).unwrap();
        let watches = [content.clone()];

        let before = FileSnapshot::capture(&watches).unwrap();
        fs::write(module.join("source/x.png"), "painting, again").unwrap();
        fs::write(module.join("source/new.png"), "added").unwrap();
        let changed = before.changed_paths(&FileSnapshot::capture(&watches).unwrap());
        assert_eq!(changed.len(), 2);
        let routed = route(
            changed,
            &BTreeSet::new(),
            &Bytes::new(),
            &roots,
            &staged,
            &asset_roots,
        );
        assert!(
            routed.quiet.is_empty() && routed.changed.is_empty(),
            "an excluded edit is not routed"
        );

        fs::write(module.join("sprites/y.png"), "sprite, again").unwrap();
        fs::remove_file(module.join("source/new.png")).unwrap();
        let routed = route(
            vec![module.join("sprites/y.png"), module.join("source/new.png")],
            &BTreeSet::new(),
            &Bytes::new(),
            &roots,
            &staged,
            &asset_roots,
        );
        assert_eq!(routed.changed, [module.join("sprites/y.png")]);
        assert!(
            routed.assets && routed.assets_only,
            "a bundle edit reloads in place"
        );

        let routed = route(
            vec![module.join(".rusty-exclude")],
            &BTreeSet::new(),
            &Bytes::new(),
            &roots,
            &staged,
            &asset_roots,
        );
        assert_eq!(routed.changed, [module.join(".rusty-exclude")]);
        assert!(
            routed.assets_only,
            "a changed declaration restages the bundle"
        );

        let mut roots = roots;
        fs::write(module.join(".rusty-exclude"), "").unwrap();
        roots.reread_exclusions().unwrap();
        assert!(!roots.excluded(&module.join("source/x.png")));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn lexical_paths_resolve_dots_like_get_full_path() {
        assert_eq!(
            lexical(Path::new("/repo/src/Game/../../content/./tuning")),
            Path::new("/repo/content/tuning")
        );
    }

    #[test]
    fn snapshot_diff_reports_added_removed_and_changed_files() {
        let stamp = |bytes| FileStamp {
            modified: None,
            bytes,
        };
        let before = FileSnapshot(BTreeMap::from([
            (PathBuf::from("/p/kept"), stamp(1)),
            (PathBuf::from("/p/edited"), stamp(1)),
            (PathBuf::from("/p/deleted"), stamp(1)),
        ]));
        let after = FileSnapshot(BTreeMap::from([
            (PathBuf::from("/p/kept"), stamp(1)),
            (PathBuf::from("/p/edited"), stamp(2)),
            (PathBuf::from("/p/added"), stamp(1)),
        ]));
        let mut changed = before.changed_paths(&after);
        changed.sort();
        assert_eq!(
            changed,
            ["/p/added", "/p/deleted", "/p/edited"].map(PathBuf::from)
        );
    }

    #[test]
    fn asset_roots_are_ui_roots_and_content_bundle_roots_only() {
        let result = serde_json::json!({
            "Properties": {
                "RustyEngineProductUiSourceRoot": "/product/ui",
                "RustyEngineProductUiRoot": "/product/ui/generated",
                "RustyEngineProductContentRoot": "/product/content",
            },
            "Items": {
                "RustyEngineContentBundle": [
                    { "Identity": "procgen", "Root": "" },
                    { "Identity": "music", "Root": "media/music" },
                ],
            },
        });
        let roots = asset_roots(Path::new("/product/src/Game.csproj"), &result).unwrap();
        assert_eq!(
            roots,
            [
                "/product/ui",
                "/product/ui/generated",
                "/product/content/procgen",
                "/product/content/media/music",
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn generated_and_tool_owned_directories_are_excluded_from_source_watches() {
        for name in IGNORED_WATCH_DIRECTORY_NAMES {
            assert!(
                ignored_watch_directory(Path::new("/product/src").join(name).as_path()),
                "{name} must not restart rusty dev"
            );
        }
        for name in ["Modules", "content", "ui", "Shaders"] {
            assert!(
                !ignored_watch_directory(Path::new("/product/src").join(name).as_path()),
                "{name} remains an authored source directory"
            );
        }
    }
}
