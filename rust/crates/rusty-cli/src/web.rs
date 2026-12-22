//! `rusty build --web`: a folder of static files any web server serves as
//! the product's browser page (web/README.md, "A product's page"). It holds
//! the page and its game worker, the renderer and sound modules (the web
//! pack's), the browser host (the runtime pack's), the product's browser
//! module (the SDK's `PublishRustyEngineWebModule`), its UI, its staged
//! Product packed in one `product.rpak`, and the bootstrap the page starts
//! from.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use product_host::{
    ProductHostBootstrapEngine, ProductHostBrowserBootstrap, ProductHostRenderOutput,
    PRODUCT_HOST_BOOTSTRAP_PATH, PRODUCT_UI_PREFIX,
};
use serde_json::Value;

/// What the page folder is built from.
pub struct Inputs<'a> {
    pub staged: &'a Path,
    /// The browser module's `dotnet publish` output.
    pub module: &'a Path,
    pub web_pack: &'a Path,
    /// The runtime pack whose `share/browser/engine` has the browser host.
    pub runtime_pack: &'a Path,
    /// The Engine pair the page is built on.
    pub pair: &'a str,
    /// The product's repository, whose commit the page names.
    pub project_directory: &'a Path,
    /// A playtest page: debug commands and containers from its site.
    pub live_debug: bool,
}

/// The browser host's own files the page takes from the runtime pack.
const BROWSER_HOST: [&str; 3] = [
    "product-browser-host.js",
    "live-debug-panel",
    "video-options",
];
/// What the page writes beside the web pack's files; each is replaced.
const WRITTEN: [&str; 6] = [
    "_framework",
    "engine",
    PRODUCT_UI_PREFIX,
    "product-content",
    "product.rpak",
    PRODUCT_HOST_BOOTSTRAP_PATH,
];

pub fn assemble(inputs: &Inputs, page: &Path) -> Result<(), String> {
    let bytes =
        fs::read(inputs.staged.join("product.json")).map_err(|error| io(inputs.staged, error))?;
    let manifest: Value = serde_json::from_slice(&bytes).map_err(manifest_error)?;
    let pack_page = inputs.web_pack.join("page");
    fs::create_dir_all(page).map_err(|error| io(page, error))?;
    // A rebuilt page has nothing of the last one's: its module's files are
    // named by their contents.
    let mut owned: Vec<PathBuf> = WRITTEN.iter().map(|name| page.join(name)).collect();
    for entry in fs::read_dir(&pack_page).map_err(|error| io(&pack_page, error))? {
        owned.push(page.join(entry.map_err(|error| io(&pack_page, error))?.file_name()));
    }
    for path in &owned {
        if path.is_dir() {
            fs::remove_dir_all(path).map_err(|error| io(path, error))?;
        } else if path.exists() {
            fs::remove_file(path).map_err(|error| io(path, error))?;
        }
    }
    copy_tree(&pack_page, page)?;
    copy_tree(
        &inputs.module.join("wwwroot/_framework"),
        &page.join("_framework"),
    )?;
    let browser = inputs.runtime_pack.join("share/browser/engine");
    for name in BROWSER_HOST {
        let from = browser.join(name);
        if from.is_dir() {
            copy_tree(&from, &page.join("engine").join(name))?;
        } else {
            fs::create_dir_all(page.join("engine")).map_err(|error| io(page, error))?;
            copy_file(&from, &page.join("engine").join(name))?;
        }
    }
    let ui_root = manifest["ui"]["root"].as_str().unwrap_or("ui");
    copy_tree(&inputs.staged.join(ui_root), &page.join(PRODUCT_UI_PREFIX))?;
    copy_ui_content(&manifest, inputs.staged, page)?;
    let report = product_container::pack_product_container(
        inputs.staged,
        &page.join(product_container::CONTAINER_NAME),
        false,
    )
    .map_err(|error| format!("RUSTY_BUILD_WEB: {error}"))?;
    let bootstrap = bootstrap(
        &bytes,
        inputs.pair,
        commit(inputs.project_directory, &owned),
        inputs.live_debug,
    )?;
    let path = page.join(PRODUCT_HOST_BOOTSTRAP_PATH);
    fs::write(
        &path,
        serde_json::to_vec_pretty(&bootstrap).expect("the bootstrap serializes"),
    )
    .map_err(|error| io(&path, error))?;
    println!(
        "Wrote the browser page {}; its product.rpak holds {} files ({} bytes)",
        page.display(),
        report.entries,
        report.bytes
    );
    Ok(())
}

/// What the page starts from (`product-bootstrap.json`): the product's
/// manifest as every page reads it, whether it is a playtest page, and what
/// it was built from.
fn bootstrap(
    manifest: &[u8],
    pair: &str,
    commit: Option<String>,
    live_debug: bool,
) -> Result<ProductHostBrowserBootstrap, String> {
    // The game worker draws the world under the page, as a window's
    // renderer does.
    let mut bootstrap =
        ProductHostBrowserBootstrap::from_manifest(manifest, ProductHostRenderOutput::Window)
            .map_err(manifest_error)?;
    bootstrap.product.commit = commit;
    bootstrap.engine = Some(ProductHostBootstrapEngine {
        pair: pair.to_owned(),
    });
    bootstrap.live_debug = live_debug.then_some(true);
    Ok(bootstrap)
}

fn manifest_error(error: serde_json::Error) -> String {
    format!("RUSTY_BUILD_WEB: the staged product.json: {error}")
}

/// The content subtrees the product opened to its UI (`content.ui`), where
/// a desktop host serves them: `product-content/<path within the content
/// root>`, so the same UI finds them on the page's site.
fn copy_ui_content(manifest: &Value, staged: &Path, page: &Path) -> Result<(), String> {
    let root = staged.join(manifest["content"]["root"].as_str().unwrap_or("content"));
    let subtrees = manifest["content"]["ui"].as_array().into_iter().flatten();
    for subtree in subtrees.filter_map(Value::as_str) {
        copy_tree(
            &root.join(subtree),
            &page.join("product-content").join(subtree),
        )?;
    }
    Ok(())
}

/// The product repository's commit, `-dirty` with changes not committed;
/// none outside a Git checkout. What the command `wrote`, when the page is
/// inside the checkout, is what it made, not what it was built from; the
/// rest of the page folder counts as the product's.
fn commit(directory: &Path, wrote: &[PathBuf]) -> Option<String> {
    let git = |arguments: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(directory)
            .args(arguments)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let head = git(&["rev-parse", "HEAD"])?;
    let top = fs::canonicalize(git(&["rev-parse", "--show-toplevel"])?).ok()?;
    // Each relative to the repository's top, joined with `/`.
    let excluded: Vec<String> = wrote
        .iter()
        .filter_map(|path| {
            let path = fs::canonicalize(path).ok()?;
            let parts: Vec<_> = path
                .strip_prefix(&top)
                .ok()?
                .iter()
                .map(|part| part.to_string_lossy())
                .collect();
            Some(format!(":(top,literal,exclude){}", parts.join("/")))
        })
        .collect();
    let mut status = vec!["status", "--porcelain", "--", ":(top)"];
    status.extend(excluded.iter().map(String::as_str));
    let dirty = !git(&status)?.is_empty();
    Some(if dirty { format!("{head}-dirty") } else { head })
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
            "RUSTY_BUILD_WEB: could not copy `{}` to `{}`: {error}",
            from.display(),
            to.display()
        )
    })
}

fn io(path: &Path, error: std::io::Error) -> String {
    format!("RUSTY_BUILD_WEB: `{}`: {error}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_bootstrap_is_the_manifest_the_page_reads_and_what_built_it() {
        let manifest = json!({
            "product": { "id": "tales", "title": "Tales" },
            "ui": { "root": "ui", "entry": "main.js" },
            "input": { "cursorMode": "unlocked", "intents": [] },
            "uiProjection": { "expectedStream": "tales", "expectedContract": "tales.v1" },
            "renderer": { "output": "stream", "presentationAspect": { "minimum": 1.5, "maximum": 2.0 } },
            "server": { "liveDebug": true },
        });
        let bootstrap = |commit: Option<&str>, live_debug| {
            let manifest = serde_json::to_vec(&manifest).unwrap();
            let bootstrap = bootstrap(
                &manifest,
                "0.1.0-dev.abc",
                commit.map(str::to_owned),
                live_debug,
            );
            serde_json::to_value(bootstrap.unwrap()).unwrap()
        };
        assert_eq!(
            bootstrap(Some("123-dirty"), false),
            json!({
                "product": { "id": "tales", "title": "Tales", "commit": "123-dirty" },
                "engine": { "pair": "0.1.0-dev.abc" },
                "ui": { "entry": "product-ui/main.js" },
                "input": { "cursorMode": "unlocked" },
                "uiProjection": { "expectedStream": "tales", "expectedContract": "tales.v1" },
                "renderer": { "output": "window", "presentationAspect": { "minimum": 1.5, "maximum": 2.0 } },
            })
        );
        // Live debug is the build's choice, not the staged manifest's.
        assert_eq!(bootstrap(None, true)["liveDebug"], json!(true));
        assert!(bootstrap(None, true)["product"].get("commit").is_none());
    }

    #[test]
    fn the_content_opened_to_the_ui_is_where_a_desktop_host_serves_it() {
        let root = tempfile::tempdir().unwrap();
        let (staged, page) = (root.path().join("staged"), root.path().join("page"));
        for (path, text) in [
            ("content/supplies/icons/lamp.svg", "<svg/>"),
            ("content/supplies/icons/large/lamp.svg", "<svg/>"),
            ("content/supplies/table.json", "{}"),
        ] {
            fs::create_dir_all(staged.join(path).parent().unwrap()).unwrap();
            fs::write(staged.join(path), text).unwrap();
        }
        let manifest = json!({ "content": { "root": "content", "ui": ["supplies/icons", "supplies/icons/large"] } });
        copy_ui_content(&manifest, &staged, &page).unwrap();
        let served = page.join("product-content/supplies");
        assert!(served.join("icons/lamp.svg").is_file());
        assert!(served.join("icons/large/lamp.svg").is_file());
        assert!(
            !served.join("table.json").exists(),
            "only the subtrees opened to the UI"
        );
    }

    #[test]
    fn a_page_written_inside_the_checkout_leaves_its_commit_clean() {
        let root = tempfile::tempdir().unwrap();
        let repository = root.path().join("product");
        let page = repository.join("page");
        let git = |arguments: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&repository)
                .args(arguments)
                .output()
                .unwrap();
            assert!(output.status.success(), "git {arguments:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        // The page folder holds a product source of its own; the command
        // writes the rest.
        fs::create_dir_all(repository.join("src")).unwrap();
        fs::create_dir_all(page.join("engine")).unwrap();
        fs::write(repository.join("src/Product.cs"), "class Product {}").unwrap();
        fs::write(page.join("Gameplay.cs"), "class Gameplay {}").unwrap();
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@localhost",
            "commit",
            "-qm",
            "product",
        ]);
        let head = git(&["rev-parse", "HEAD"]);
        fs::write(page.join("index.html"), "<!doctype html>").unwrap();
        fs::write(page.join("engine/host.js"), "").unwrap();
        let wrote = [page.join("index.html"), page.join("engine")];
        assert_eq!(commit(&repository, &wrote), Some(head.clone()));
        let edited = |path: &Path| {
            let original = fs::read_to_string(path).unwrap();
            fs::write(path, format!("{original} // edited")).unwrap();
            let marked = commit(&repository, &wrote);
            fs::write(path, original).unwrap();
            marked
        };
        let dirty = Some(format!("{head}-dirty"));
        assert_eq!(edited(&repository.join("src/Product.cs")), dirty);
        assert_eq!(edited(&page.join("Gameplay.cs")), dirty);
        assert_eq!(commit(&repository, &wrote), Some(head));
    }
}
