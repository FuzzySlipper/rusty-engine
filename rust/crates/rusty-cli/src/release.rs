//! `rusty build --release`: a directory a player unpacks and runs, with no
//! `rusty`, SDK, .NET install or checkout. It holds the packed Product, the
//! runtime pack's host with the libraries its window needs and the licences,
//! the .NET runtime the product and its tools target, the product's tools,
//! and a launcher named after the product.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

/// The release's own top-level directories, replaced on every assembly.
/// Anything else (containers a player installed beside `product.rpak`) stays.
const OWNED: [&str; 5] = ["bin", "lib", "share", "dotnet", "tools"];

/// What the SDK's release targets reported for the product.
pub struct Inputs<'a> {
    pub staged: &'a Path,
    pub launcher_name: &'a str,
    pub tools: &'a Path,
    /// The building SDK's .NET root (`NetCoreRoot`), which holds every
    /// runtime installed beside it, and the SDK's own runtime version
    /// (`BundledNETCoreAppPackageVersion`), used when no runtimeconfig names
    /// one.
    pub dotnet_root: &'a Path,
    pub runtime_version: &'a str,
    /// The runtime pack (a desktop pack for window output) the host comes from.
    pub pack: &'a Path,
}

pub fn assemble(inputs: &Inputs, release: &Path, compress: bool) -> Result<PathBuf, String> {
    let launcher_name = inputs.launcher_name.trim();
    if launcher_name.is_empty()
        || launcher_name.contains(['/', '\\'])
        || matches!(launcher_name, "." | "..")
    {
        return Err(format!(
            "RUSTY_BUILD_RELEASE: RustyEngineProductLauncherName `{launcher_name}` must be a plain file name"
        ));
    }
    let manifest = fs::read(inputs.staged.join("product.json")).map_err(|error| {
        format!("RUSTY_BUILD_RELEASE: could not read the staged product.json: {error}")
    })?;
    let manifest: Value = serde_json::from_slice(&manifest).map_err(|error| {
        format!("RUSTY_BUILD_RELEASE: the staged product.json is invalid JSON: {error}")
    })?;
    let report = product_container::pack_product(inputs.staged, release, compress)
        .map_err(|error| format!("RUSTY_BUILD_RELEASE: {error}"))?;
    println!(
        "Packed {} files ({} bytes) into {}; {} native files beside it",
        report.packed_files,
        report.container_bytes,
        report.container.display(),
        report.loose_files.len()
    );
    // Packing first refuses a release directory that holds the staged
    // Product (or lies inside it) before anything there is removed.
    for owned in OWNED {
        let path = release.join(owned);
        if path.is_dir() {
            fs::remove_dir_all(&path).map_err(|error| io(&path, error))?;
        }
    }

    // The host, and the libraries it loads from beside itself on Windows
    // (nethost, ANGLE, DXC for DX12) and with DLSS (NGX's library).
    let pack_bin = inputs.pack.join("bin");
    let bin = release.join("bin");
    fs::create_dir_all(&bin).map_err(|error| io(&bin, error))?;
    let host = format!("rusty-product-host{}", env::consts::EXE_SUFFIX);
    copy_file(&pack_bin.join(&host), &bin.join(&host))?;
    for entry in fs::read_dir(&pack_bin).map_err(|error| io(&pack_bin, error))? {
        let entry = entry.map_err(|error| io(&pack_bin, error))?;
        let name = entry.file_name();
        let library = name.to_str().is_some_and(|name| {
            name.ends_with(".dll") || name.contains(".so") || name.ends_with(".dylib")
        });
        if library && entry.path().is_file() {
            copy_file(&entry.path(), &bin.join(&name))?;
        }
    }
    let window = manifest["renderer"]["output"] == "window";
    if window && manifest["renderer"]["windowUi"] == "chromium" {
        copy_tree(&inputs.pack.join("lib/cef"), &release.join("lib/cef"))?;
    }
    // The host serves the UI page from its browser shell in both outputs.
    copy_tree(
        &inputs.pack.join("share/browser"),
        &release.join("share/browser"),
    )?;
    copy_tree(
        &inputs.pack.join("share/third-party"),
        &release.join("share/third-party"),
    )?;

    let tools = tool_names(inputs.tools)?;
    if manifest["coreclr"].is_object() || !tools.is_empty() {
        let mut configs = Vec::new();
        if let Some(config) = manifest["coreclr"]["runtimeconfig"].as_str() {
            configs.push(inputs.staged.join(config));
        }
        for tool in &tools {
            let directory = inputs.tools.join(tool);
            for entry in fs::read_dir(&directory).map_err(|error| io(&directory, error))? {
                let path = entry.map_err(|error| io(&directory, error))?.path();
                if path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(".runtimeconfig.json"))
                {
                    configs.push(path);
                }
            }
        }
        copy_dotnet(
            inputs.dotnet_root,
            &targeted_runtimes(&configs, inputs.runtime_version)?,
            release,
        )?;
    }
    if !tools.is_empty() {
        copy_tree(inputs.tools, &release.join("tools"))?;
    }

    let launcher = release.join(format!("{launcher_name}{}", env::consts::EXE_SUFFIX));
    copy_file(
        &pack_bin.join(format!("rusty-launcher{}", env::consts::EXE_SUFFIX)),
        &launcher,
    )?;
    println!(
        "Release written to {}: run {}{}",
        release.display(),
        launcher.display(),
        if tools.is_empty() {
            String::new()
        } else {
            format!("; tools: {}", tools.join(", "))
        }
    );
    Ok(launcher)
}

/// The tool directories the SDK published, one per tool project.
fn tool_names(tools: &Path) -> Result<Vec<String>, String> {
    if !tools.is_dir() {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(tools).map_err(|error| io(tools, error))? {
        let entry = entry.map_err(|error| io(tools, error))?;
        if entry.path().is_dir() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort();
    Ok(names)
}

/// How far the host may move from a runtimeconfig's framework version
/// (`runtimeOptions.rollForward`), as far as which installed runtime a
/// release carries: the one the host will pick from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum RollForward {
    /// `Disable`: exactly the version named.
    Disable,
    /// `LatestPatch`: the newest patch of its major and minor version.
    LatestPatch,
    /// `Minor` (the default), `LatestMinor`: the newest of its major version.
    Minor,
    /// `Major`: as `Minor`; without its major version, the newest patch of
    /// the lowest minor of the lowest higher major.
    Major,
    /// `LatestMajor`: the newest of any major version.
    LatestMajor,
}

impl RollForward {
    /// The installed runtime (`installed`, oldest first) the host picks for
    /// `version` under this policy. A release version rolls forward only to
    /// release versions; `Disable` takes the very version named.
    fn pick<'a>(self, installed: &'a [PathBuf], version: &str) -> Option<&'a PathBuf> {
        let name = |path: &PathBuf| {
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_owned()
        };
        if self == RollForward::Disable {
            return installed.iter().find(|path| name(path) == version);
        }
        let wanted = version_key(Path::new(version));
        let release = !version.contains('-');
        let mut candidates = installed
            .iter()
            .filter(|path| version_key(path) >= wanted && (!release || !name(path).contains('-')));
        let same =
            |path: &&PathBuf, parts: usize| version_key(path).get(..parts) == wanted.get(..parts);
        match self {
            RollForward::Disable => None,
            RollForward::LatestPatch => candidates.rfind(|path| same(path, 2)),
            RollForward::Minor => candidates.rfind(|path| same(path, 1)),
            RollForward::LatestMajor => candidates.next_back(),
            RollForward::Major => {
                let candidates: Vec<_> = candidates.collect();
                candidates
                    .iter()
                    .rfind(|path| same(path, 1))
                    .or_else(|| {
                        let lowest = version_key(candidates.first()?);
                        candidates
                            .iter()
                            .rfind(|path| version_key(path).get(..2) == lowest.get(..2))
                    })
                    .copied()
            }
        }
    }
}

/// The `Microsoft.NETCore.App` versions the runtimeconfigs at `configs`
/// ask for, each with its roll-forward policy, or the SDK's own when none
/// names one. A product and its tools run on the runtime they target, which
/// need not be the building SDK's: a machine whose newest SDK is .NET 11
/// still builds a .NET 10 product.
fn targeted_runtimes(
    configs: &[PathBuf],
    sdk_runtime: &str,
) -> Result<Vec<(String, RollForward)>, String> {
    let mut targeted = Vec::new();
    for path in configs {
        let config: Value = fs::read(path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()))
            .map_err(|error| {
                format!(
                    "RUSTY_BUILD_RELEASE: could not read `{}`: {error}",
                    path.display()
                )
            })?;
        let options = &config["runtimeOptions"];
        let roll_forward = match options["rollForward"]
            .as_str()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("disable") => RollForward::Disable,
            Some("latestpatch") => RollForward::LatestPatch,
            Some("major") => RollForward::Major,
            Some("latestmajor") => RollForward::LatestMajor,
            _ => RollForward::Minor,
        };
        let frameworks = options["frameworks"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(Some(&options["framework"]));
        for framework in frameworks {
            if framework["name"] == "Microsoft.NETCore.App" {
                if let Some(version) = framework["version"].as_str() {
                    targeted.push((version.to_owned(), roll_forward));
                }
            }
        }
    }
    if targeted.is_empty() {
        targeted.push((sdk_runtime.to_owned(), RollForward::Minor));
    }
    targeted.sort_by(|a, b| {
        version_key(Path::new(&a.0))
            .cmp(&version_key(Path::new(&b.0)))
            .then(a.1.cmp(&b.1))
    });
    targeted.dedup();
    Ok(targeted)
}

/// The .NET runtime as a private .NET root: the newest hostfxr, for each
/// targeted version the installed shared framework the host would pick for
/// it under its roll-forward policy, and their licences. The host and the
/// tools' apphosts use it from `dotnet/`.
fn copy_dotnet(
    root: &Path,
    targeted: &[(String, RollForward)],
    release: &Path,
) -> Result<(), String> {
    let installed_root = root.join("shared/Microsoft.NETCore.App");
    let installed = versions_in(&installed_root)?;
    let mut frameworks = Vec::new();
    for (version, roll_forward) in targeted {
        let framework = roll_forward.pick(&installed, version).ok_or_else(|| {
            format!(
                "RUSTY_BUILD_RELEASE: the product targets .NET runtime {version} (rollForward {roll_forward:?}), but `{}` has no runtime it can run on; install the .NET SDK or runtime it needs there",
                installed_root.display(),
            )
        })?;
        if !frameworks.contains(framework) {
            frameworks.push(framework.clone());
        }
    }
    let fxr_versions = root.join("host/fxr");
    let fxr = versions_in(&fxr_versions)?.pop().ok_or_else(|| {
        format!(
            "RUSTY_BUILD_RELEASE: no hostfxr in `{}`",
            fxr_versions.display()
        )
    })?;
    let target = release.join("dotnet");
    copy_tree(
        &fxr,
        &target
            .join("host/fxr")
            .join(fxr.file_name().unwrap_or_default()),
    )?;
    for framework in frameworks {
        copy_tree(
            &framework,
            &target
                .join("shared/Microsoft.NETCore.App")
                .join(framework.file_name().unwrap_or_default()),
        )?;
    }
    let licences = release.join("share/third-party/dotnet");
    fs::create_dir_all(&licences).map_err(|error| io(&licences, error))?;
    for file in ["LICENSE.txt", "ThirdPartyNotices.txt"] {
        copy_file(&root.join(file), &licences.join(file))?;
    }
    Ok(())
}

/// The version directories in `directory`, oldest first.
fn versions_in(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let mut versions: Vec<PathBuf> = fs::read_dir(directory)
        .map_err(|error| io(directory, error))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_dir())
        .collect();
    versions.sort_by_key(|path| version_key(path));
    Ok(versions)
}

/// `10.0.12` orders as (10, 0, 12); a prerelease suffix is ignored.
fn version_key(path: &Path) -> Vec<u64> {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .split(['.', '-'])
        .map_while(|part| part.parse().ok())
        .collect()
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|error| io(to, error))?;
    for entry in fs::read_dir(from).map_err(|error| io(from, error))? {
        let entry = entry.map_err(|error| io(from, error))?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        if source.is_dir() {
            copy_tree(&source, &target)?;
        } else {
            copy_file(&source, &target)?;
        }
    }
    Ok(())
}

fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    fs::copy(from, to).map(drop).map_err(|error| {
        format!(
            "RUSTY_BUILD_RELEASE: could not copy `{}` to `{}`: {error}",
            from.display(),
            to.display()
        )
    })
}

fn io(path: &Path, error: std::io::Error) -> String {
    format!("RUSTY_BUILD_RELEASE: `{}`: {error}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn a_release_holds_the_host_runtime_tools_and_a_named_launcher() {
        let root = tempfile::tempdir().unwrap();
        let (staged, pack, dotnet, tools, release) = (
            root.path().join("staged"),
            root.path().join("pack"),
            root.path().join("dotnet"),
            root.path().join("tools"),
            root.path().join("release"),
        );
        write(
            &staged.join("product.json"),
            br#"{"product":{"id":"game"},"coreclr":{"assembly":"coreclr/Game.dll"},"ui":{"root":"ui"},"content":{"root":"content"},"renderer":{"output":"window","windowUi":"servo"}}"#,
        );
        write(&staged.join("ui/main.js"), b"ui");
        write(&staged.join("content/a.txt"), b"a");
        write(&staged.join("coreclr/Game.dll"), b"dll");
        let exe = env::consts::EXE_SUFFIX;
        for binary in [
            "rusty-product-host",
            "rusty-launcher",
            "rusty",
            "rusty-scene-render",
        ] {
            write(&pack.join(format!("bin/{binary}{exe}")), binary.as_bytes());
        }
        write(&pack.join("bin/nethost.dll"), b"nethost");
        // The pack's debug information, which a release leaves behind.
        write(&pack.join("bin/.debug/rusty-product-host.debug"), b"debug");
        write(&pack.join("bin/rusty_product_host.pdb"), b"pdb");
        write(&pack.join("lib/cef/libcef.so"), b"cef");
        write(&pack.join("share/browser/index.html"), b"shell");
        write(&pack.join("share/third-party/NOTICES.txt"), b"notices");
        write(&dotnet.join("host/fxr/10.0.9/libhostfxr.so"), b"old fxr");
        write(&dotnet.join("host/fxr/10.0.12/libhostfxr.so"), b"fxr");
        write(
            &dotnet.join("shared/Microsoft.NETCore.App/10.0.12/System.Runtime.dll"),
            b"runtime",
        );
        write(&dotnet.join("LICENSE.txt"), b"MIT");
        write(&dotnet.join("ThirdPartyNotices.txt"), b"notices");
        write(&tools.join("Import/Import.dll"), b"tool");
        // A container a player installed, and a stale host directory.
        write(&release.join("data.rpak"), b"installed");
        write(&release.join("bin/stale"), b"stale");

        let inputs = Inputs {
            staged: &staged,
            launcher_name: "My Game",
            tools: &tools,
            dotnet_root: &dotnet,
            runtime_version: "10.0.12",
            pack: &pack,
        };
        let launcher = assemble(&inputs, &release, false).unwrap();

        assert_eq!(launcher, release.join(format!("My Game{exe}")));
        assert_eq!(fs::read(&launcher).unwrap(), b"rusty-launcher");
        assert!(release.join("product.rpak").is_file());
        assert!(release.join("coreclr/Game.dll").is_file());
        assert!(release
            .join(format!("bin/rusty-product-host{exe}"))
            .is_file());
        assert!(release.join("bin/nethost.dll").is_file());
        assert!(!release.join(format!("bin/rusty{exe}")).exists());
        assert!(!release
            .join(format!("bin/rusty-scene-render{exe}"))
            .exists());
        assert!(!release.join("bin/stale").exists());
        assert!(!release.join("bin/.debug").exists());
        assert!(!release.join("bin/rusty_product_host.pdb").exists());
        assert!(!release.join("lib").exists(), "Servo needs no lib/cef");
        assert!(release.join("share/browser/index.html").is_file());
        assert!(release.join("share/third-party/NOTICES.txt").is_file());
        assert!(release
            .join("share/third-party/dotnet/LICENSE.txt")
            .is_file());
        assert!(release
            .join("dotnet/host/fxr/10.0.12/libhostfxr.so")
            .is_file());
        assert!(!release.join("dotnet/host/fxr/10.0.9").exists());
        assert!(release
            .join("dotnet/shared/Microsoft.NETCore.App/10.0.12/System.Runtime.dll")
            .is_file());
        assert!(release.join("tools/Import/Import.dll").is_file());
        assert_eq!(fs::read(release.join("data.rpak")).unwrap(), b"installed");
    }

    /// A machine whose newest SDK is .NET 11 builds a .NET 10 product: the
    /// release carries the newest installed 10.x runtime, which the product
    /// and its tools run on, not the SDK's own 11.x one.
    #[test]
    fn a_release_carries_the_runtime_its_product_and_tools_target() {
        let root = tempfile::tempdir().unwrap();
        let (staged, pack, dotnet, tools, release) = (
            root.path().join("staged"),
            root.path().join("pack"),
            root.path().join("dotnet"),
            root.path().join("tools"),
            root.path().join("release"),
        );
        let config = |version: &str| {
            format!(
                r#"{{"runtimeOptions":{{"tfm":"net10.0","framework":{{"name":"Microsoft.NETCore.App","version":"{version}"}}}}}}"#
            )
        };
        write(
            &staged.join("product.json"),
            br#"{"product":{"id":"game"},"coreclr":{"assembly":"coreclr/Game.dll","runtimeconfig":"coreclr/Game.runtimeconfig.json"},"ui":{"root":"ui"},"content":{"root":"content"},"renderer":{"output":"stream"}}"#,
        );
        write(&staged.join("ui/main.js"), b"ui");
        write(&staged.join("content/a.txt"), b"a");
        write(&staged.join("coreclr/Game.dll"), b"dll");
        write(
            &staged.join("coreclr/Game.runtimeconfig.json"),
            config("10.0.0").as_bytes(),
        );
        write(&tools.join("Cli/Cli.dll"), b"tool");
        write(
            &tools.join("Cli/Cli.runtimeconfig.json"),
            config("10.0.0").as_bytes(),
        );
        let exe = env::consts::EXE_SUFFIX;
        for binary in ["rusty-product-host", "rusty-launcher"] {
            write(&pack.join(format!("bin/{binary}{exe}")), binary.as_bytes());
        }
        write(&pack.join("share/browser/index.html"), b"shell");
        write(&pack.join("share/third-party/NOTICES.txt"), b"notices");
        write(&dotnet.join("host/fxr/10.0.12/libhostfxr.so"), b"fxr 10");
        write(&dotnet.join("host/fxr/11.0.1/libhostfxr.so"), b"fxr 11");
        for version in ["9.0.4", "10.0.9", "10.0.12", "11.0.1"] {
            write(
                &dotnet.join(format!(
                    "shared/Microsoft.NETCore.App/{version}/System.Runtime.dll"
                )),
                version.as_bytes(),
            );
        }
        write(&dotnet.join("LICENSE.txt"), b"MIT");
        write(&dotnet.join("ThirdPartyNotices.txt"), b"notices");

        let inputs = Inputs {
            staged: &staged,
            launcher_name: "game",
            tools: &tools,
            dotnet_root: &dotnet,
            runtime_version: "11.0.1",
            pack: &pack,
        };
        assemble(&inputs, &release, false).unwrap();

        let shared = release.join("dotnet/shared/Microsoft.NETCore.App");
        assert_eq!(versions_in(&shared).unwrap(), vec![shared.join("10.0.12")]);
        assert!(release
            .join("dotnet/host/fxr/11.0.1/libhostfxr.so")
            .is_file());
        assert!(!release.join("dotnet/host/fxr/10.0.12").exists());
        assert!(release.join("tools/Cli/Cli.dll").is_file());

        // With no 10.x runtime installed, the release is refused.
        fs::remove_dir_all(dotnet.join("shared/Microsoft.NETCore.App/10.0.9")).unwrap();
        fs::remove_dir_all(dotnet.join("shared/Microsoft.NETCore.App/10.0.12")).unwrap();
        let error = assemble(&inputs, &release, false).unwrap_err();
        assert!(error.contains("targets .NET runtime 10.0.0"), "{error}");
    }

    #[test]
    fn a_release_carries_the_runtime_a_roll_forward_policy_picks() {
        let root = tempfile::tempdir().unwrap();
        for version in [
            "10.0.0",
            "10.0.12",
            "10.0.14",
            "10.1.3",
            "11.0.0-rc.1",
            "11.0.2",
            "11.2.0",
            "12.0.1",
        ] {
            write(
                &root.path().join(format!(
                    "shared/Microsoft.NETCore.App/{version}/System.Runtime.dll"
                )),
                version.as_bytes(),
            );
        }
        write(&root.path().join("host/fxr/10.1.3/libhostfxr.so"), b"fxr");
        write(&root.path().join("LICENSE.txt"), b"MIT");
        write(&root.path().join("ThirdPartyNotices.txt"), b"notices");
        let carried = |policy: Option<&str>, version: &str| {
            let configs = root
                .path()
                .join(format!("{}-{version}", policy.unwrap_or("default")));
            let config = configs.join("App.runtimeconfig.json");
            let roll_forward = policy
                .map(|policy| format!(r#""rollForward":"{policy}","#))
                .unwrap_or_default();
            write(
                &config,
                format!(
                    r#"{{"runtimeOptions":{{{roll_forward}"framework":{{"name":"Microsoft.NETCore.App","version":"{version}"}}}}}}"#
                )
                .as_bytes(),
            );
            let release = configs.join("release");
            copy_dotnet(
                root.path(),
                &targeted_runtimes(&[config], "10.1.3").unwrap(),
                &release,
            )?;
            let shared = release.join("dotnet/shared/Microsoft.NETCore.App");
            Ok::<_, String>(
                versions_in(&shared)
                    .unwrap()
                    .iter()
                    .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(carried(Some("Disable"), "10.0.12").unwrap(), ["10.0.12"]);
        assert_eq!(
            carried(Some("Disable"), "11.0.0-rc.1").unwrap(),
            ["11.0.0-rc.1"]
        );
        // The same numbers with another prerelease suffix are another runtime.
        let error = carried(Some("Disable"), "11.0.0").unwrap_err();
        assert!(error.contains("11.0.0 (rollForward Disable)"), "{error}");
        assert!(carried(Some("Disable"), "10.0.13").is_err());
        assert_eq!(carried(Some("LatestPatch"), "10.0.0").unwrap(), ["10.0.14"]);
        assert_eq!(carried(None, "10.0.0").unwrap(), ["10.1.3"]);
        // A release version rolls forward to release versions only.
        assert_eq!(carried(None, "11.0.0").unwrap(), ["11.2.0"]);
        assert_eq!(carried(Some("LatestMajor"), "10.0.0").unwrap(), ["12.0.1"]);
        assert_eq!(carried(Some("Major"), "11.0.0").unwrap(), ["11.2.0"]);
        // Without its major version, Major takes the lowest higher major's
        // lowest minor version.
        assert_eq!(carried(Some("Major"), "8.0.0").unwrap(), ["10.0.14"]);
        assert!(carried(None, "8.0.0").is_err());
    }

    #[test]
    fn a_release_holding_the_staged_product_is_refused_before_anything_is_removed() {
        let project = tempfile::tempdir().unwrap();
        let staged = project.path().join("obj/Rusty.Engine/Product");
        write(
            &staged.join("product.json"),
            br#"{"ui":{"root":"ui"},"content":{"root":"content"}}"#,
        );
        write(&staged.join("ui/main.js"), b"ui");
        write(&project.path().join("tools/Import.cs"), b"tool source");
        let inputs = Inputs {
            staged: &staged,
            launcher_name: "Game",
            tools: project.path(),
            dotnet_root: project.path(),
            runtime_version: "10.0.0",
            pack: project.path(),
        };
        let error = assemble(&inputs, project.path(), false).unwrap_err();
        assert!(error.contains("PRODUCT_PACK_OVERLAP"), "{error}");
        assert_eq!(
            fs::read(project.path().join("tools/Import.cs")).unwrap(),
            b"tool source"
        );
    }

    #[test]
    fn a_launcher_name_with_a_separator_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let inputs = Inputs {
            staged: root.path(),
            launcher_name: "../Game",
            tools: root.path(),
            dotnet_root: root.path(),
            runtime_version: "10.0.0",
            pack: root.path(),
        };
        let error = assemble(&inputs, &root.path().join("release"), false).unwrap_err();
        assert!(error.contains("plain file name"), "{error}");
    }
}
