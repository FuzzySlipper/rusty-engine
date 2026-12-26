//! `rusty asset cube-objects`: the models of the Voxel Lab as the files a game
//! opens, checked. A running product trusts them; the checks are here.

use std::{collections::BTreeMap, fs, path::Path};

use serde_json::{json, Value};
use voxel_asset::cube_object::{pack, CUBE_OBJECT_EXTENSION};

use crate::arguments::CubeObjectsOptions;

/// The report, and whether every model was packed.
pub(crate) fn pack_all(options: &CubeObjectsOptions) -> Result<(Value, bool), String> {
    let failed = |path: &Path, error: String| {
        format!("RUSTY_ASSET_CUBE_OBJECTS: `{}`: {error}", path.display())
    };
    let mut models = Vec::new();
    let mut from = BTreeMap::new();
    let mut packed = Vec::new();
    for path in &options.files {
        let text = fs::read_to_string(path).map_err(|error| failed(path, error.to_string()))?;
        let found = pack(&text).map_err(|error| failed(path, error))?;
        if found.is_empty() {
            return Err(failed(path, "it has no `voxel_model`".to_owned()));
        }
        for mut model in found {
            if let Some(other) = from.insert(model.id.clone(), path) {
                let other = other.display();
                (model.errors).push(format!("`{other}` has a model of this id too"));
                model.object = None;
            }
            let cells: usize = (model.object.iter().flat_map(|object| &object.bodies))
                .map(|body| body.cells().filter(|&look| look > 0).count())
                .sum();
            models.push(json!({
                "id": model.id,
                "path": path.display().to_string(),
                "packed": model.object.is_some(),
                "bodies": model.object.as_ref().map_or(0, |object| object.bodies.len()),
                "cells": cells,
                "errors": model.errors,
                "warnings": model.warnings,
            }));
            packed.push(model.object);
        }
    }
    // All or none, so that a folder never has half of a change.
    let whole = packed.iter().all(Option::is_some);
    if let (true, Some(folder)) = (whole, &options.out) {
        fs::create_dir_all(folder).map_err(|error| failed(folder, error.to_string()))?;
        for object in packed.iter().flatten() {
            let path = folder.join(format!("{}{CUBE_OBJECT_EXTENSION}", object.id));
            let file = serde_json::to_vec(object).expect("a cube object is JSON");
            // An equal file keeps its time, so a running game reads only what changed.
            if fs::read(&path).is_ok_and(|there| there == file) {
                continue;
            }
            fs::write(&path, file).map_err(|error| failed(&path, error.to_string()))?;
        }
    }
    Ok((json!({ "models": models }), whole))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, row: &str) -> String {
        format!(
            r#"{{ "type": "voxel_model", "id": "{id}", "size": [3, 1, 1],
                "legend": {{ "w": "oak" }}, "layers": [{{ "rows": ["{row}"] }}] }}"#
        )
    }

    #[test]
    fn models_are_written_together_or_not_at_all() {
        let folder = tempfile::tempdir().expect("a folder");
        let (source, out) = (
            folder.path().join("props.json"),
            folder.path().join("objects"),
        );
        let mut options = CubeObjectsOptions {
            files: vec![source.clone()],
            out: Some(out.clone()),
        };
        let mut with = |first: &str, options: &CubeObjectsOptions| {
            let file = format!("[{}, {}]", model("plank", first), model("peg", "w.."));
            fs::write(&source, file).expect("the models");
            pack_all(options).expect("a report")
        };
        let (report, whole) = with("w.w", &options);
        assert!(!whole && !out.exists());
        assert_eq!(report["models"][1]["packed"], true);
        assert!(with("www", &options).1);
        let plank = fs::read(out.join("plank.cubeobject")).expect("its file");
        let plank = voxel_asset::cube_object::read(&plank).expect("a cube object");
        assert_eq!(
            (plank.id.as_str(), plank.bodies[0].size),
            ("plank", [3, 1, 1])
        );

        // Two of one name would be one file.
        options.files.push(source.clone());
        let (report, whole) = with("www", &options);
        assert!(!whole, "{report}");
    }
}
