//! Composes the renderer's own shaders, and links what DLSS needs.

use render_shaders::{kept, Shaders};

#[path = "src/shaders/own.rs"]
mod own;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/shaders/own.rs");
    keep_own_shaders();
    // NGX's static library, which `dlss_wgpu` links, reads the Windows
    // registry but does not link advapi32: a build with DLSS on Windows
    // links it here.
    if std::env::var_os("CARGO_FEATURE_DLSS").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
    {
        println!("cargo:rustc-link-lib=advapi32");
    }
}

/// Composed here once, not at every start: a file for each, and `own.rs`,
/// which names them in the list's order (`src/shaders.rs` includes it).
fn keep_own_shaders() {
    let folder = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo names it"));
    let mut shaders = Shaders::new();
    let mut files = String::from("&[\n");
    let rays = std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("wasm32");
    for (index, (entry, features)) in own::own(rays).into_iter().enumerate() {
        let module = shaders
            .compose(entry, features)
            .expect("the standard family composes");
        let file = folder.join(format!("{index}-{entry:?}.module"));
        std::fs::write(&file, kept(&module)).expect("the build's folder takes it");
        files.push_str(&format!("include_bytes!({file:?}),\n"));
    }
    files.push(']');
    std::fs::write(folder.join("own.rs"), files).expect("the build's folder takes it");
}
