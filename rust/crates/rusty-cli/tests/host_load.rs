#![cfg(unix)]
//! A host this machine cannot load (a missing library, a glibc older than the
//! pair's) ends `rusty dev` with the loader's own words, instead of a pause
//! that waits for an edit which cannot help. A host that loads and then fails
//! still pauses.
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
};

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `rusty dev` on an empty product, with `host` as the runtime pack's host.
fn dev(name: &str, host: &str) -> (PathBuf, OwnedChild) {
    let root =
        std::env::temp_dir().join(format!("rusty-dev-host-load-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join("product")).unwrap();
    fs::write(root.join("product/product.json"), "{}").unwrap();
    fs::write(root.join("product.csproj"), "<Project/>").unwrap();
    let dotnet = r#"#!/bin/sh
for argument in "$@"; do
  case "$argument" in
    -getResultOutputFile:*)
      printf '{"Properties":{"RustyEngineStagedProductDirectory":"%s/product","RustyEngineWatchPaths":"%s/product.csproj"}}' \
        "$LOAD_TEST_ROOT" "$LOAD_TEST_ROOT" > "${argument#-getResultOutputFile:}";;
  esac
done
"#;
    for (name, script) in [("dotnet", dotnet), ("rusty-product-host", host)] {
        let path = root.join("bin").join(name);
        fs::write(&path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = std::env::var("PATH").unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .args(["dev", "--project"])
        .arg(root.join("product.csproj"))
        .arg("--runtime")
        .arg(&root)
        .env("LOAD_TEST_ROOT", &root)
        .env("PATH", format!("{}:{path}", root.join("bin").display()))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    (root, OwnedChild(child))
}

#[test]
fn a_host_this_machine_cannot_load_ends_rusty_dev_with_the_reason() {
    // What glibc's loader prints, and the codes it exits with.
    for (name, reason, code) in [
        (
            "library",
            "error while loading shared libraries: libasound.so.2: cannot open shared object file: No such file or directory",
            127,
        ),
        (
            "glibc",
            "/lib/x86_64-linux-gnu/libm.so.6: version `GLIBC_2.43' not found",
            1,
        ),
    ] {
        let (root, mut child) = dev(
            name,
            &format!("#!/bin/sh\ncat >&2 <<'END'\n$0: {reason}\nEND\nexit {code}\n"),
        );
        let (mut output, mut errors) = (String::new(), String::new());
        child.0.stdout.take().unwrap().read_to_string(&mut output).unwrap();
        child.0.stderr.take().unwrap().read_to_string(&mut errors).unwrap();
        assert!(!child.0.wait().unwrap().success(), "{output}\n{errors}");
        let told = errors
            .split_once("RUSTY_DEV_HOST_LOAD")
            .unwrap_or_else(|| panic!("{output}\n{errors}"))
            .1;
        assert!(told.contains(reason), "{errors}");
        assert!(told.contains("What a machine needs"), "{errors}");
        assert!(!output.contains("restart-backoff"), "{output}");
        assert!(!output.contains("paused-fault"), "{output}");
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_host_that_loads_and_then_fails_still_pauses() {
    let (root, mut child) = dev(
        "crash",
        "#!/bin/sh\n[ \"$1\" = --version ] && exit 0\nexit 1\n",
    );
    let paused = BufReader::new(child.0.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .any(|line| line.contains("paused-fault"));
    assert!(paused, "rusty dev ended instead of pausing");
    drop(child);
    fs::remove_dir_all(root).unwrap();
}
