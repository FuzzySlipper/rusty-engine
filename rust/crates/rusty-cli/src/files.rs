//! Copying what `rusty build` puts into a release or a browser page.

use std::{fs, path::Path};

pub fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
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

pub fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    fs::copy(from, to).map(drop).map_err(|error| {
        format!(
            "RUSTY_BUILD: could not copy `{}` to `{}`: {error}",
            from.display(),
            to.display()
        )
    })
}

pub fn io(path: &Path, error: std::io::Error) -> String {
    format!("RUSTY_BUILD: `{}`: {error}", path.display())
}
