fn main() {
    // A desktop host loads libcef from the runtime pack's lib/cef.
    if std::env::var_os("CARGO_FEATURE_DESKTOP").is_none() {
        return;
    }
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        // welding loads libcef on first use (`cef_loader`); a subprocess
        // Chromium started finds it through this search path.
        Ok("linux") => {
            println!("cargo:rustc-link-arg-bin=rusty-product-host=-Wl,-rpath,$ORIGIN/../lib/cef");
        }
        // Windows has no rpath: libcef.dll loads on first use, after welding
        // has pointed the DLL search at lib/cef (SetDllDirectoryW).
        Ok("windows") => {
            println!("cargo:rustc-link-arg-bin=rusty-product-host=/DELAYLOAD:libcef.dll");
            println!("cargo:rustc-link-arg-bin=rusty-product-host=delayimp.lib");
            // Without a manifest that names Windows 10, kernel32.dll in
            // C:\Windows\System32 reads as Windows 8's. Chromium looks for
            // it in the working folder first, so a game started there ("as
            // administrator") stopped at a check for a known version.
            let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("host.manifest");
            println!("cargo:rerun-if-changed={}", manifest.display());
            println!("cargo:rustc-link-arg-bin=rusty-product-host=/MANIFEST:EMBED");
            println!(
                "cargo:rustc-link-arg-bin=rusty-product-host=/MANIFESTINPUT:{}",
                manifest.display()
            );
        }
        _ => {}
    }
}
