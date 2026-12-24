//! `--record` and `--replay`: a session's folder (docs/replay.md). It holds
//! the tape, the saves as the session found them, and what was recorded.

use std::{
    fs,
    path::{Path, PathBuf},
};

use runtime_replay::Tape;
use serde::{Deserialize, Serialize};

const TAPE: &str = "session.jsonl.zst";
const ABOUT: &str = "recording.json";
const SAVES: &str = "persistence";
/// Where the window's web engine keeps the UI page's storage, in the saves.
pub(crate) const UI_PROFILE: &str = "desktop-ui";

/// What was recorded, for a replay and for who reads it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct About {
    pub product: String,
    /// The Engine commit of the runtime pack, where it states one.
    pub engine: Option<String>,
    pub target: String,
    /// A product reads this number in its input bindings.
    pub runtime_instance_id: u64,
}

/// A session's folder, open for as long as the product runs.
pub(crate) struct SessionFolder {
    pub tape: Option<Tape>,
    /// Where the product's saves are: a replay has its own.
    pub persistence_root: Option<PathBuf>,
    pub about: About,
    /// A replay's saves, removed with this.
    scratch: Option<PathBuf>,
}

impl Drop for SessionFolder {
    fn drop(&mut self) {
        if let Some(scratch) = &self.scratch {
            let _ = fs::remove_dir_all(scratch);
        }
    }
}

/// Starts a recording in `folder`, or beside it (`folder-2`) when it holds
/// one already: every start of the product is a session of its own.
pub(crate) fn record(
    folder: &Path,
    saves: Option<PathBuf>,
    about: About,
) -> Result<SessionFolder, String> {
    let folder = (1..)
        .map(|number| match number {
            1 => folder.to_owned(),
            number => {
                let mut name = folder.as_os_str().to_owned();
                name.push(format!("-{number}"));
                PathBuf::from(name)
            }
        })
        .find(|folder| !folder.join(ABOUT).exists())
        .expect("some number is free");
    let failed = |error: std::io::Error| format!("RECORDING: {}: {error}", folder.display());
    fs::create_dir_all(&folder).map_err(failed)?;
    if let Some(saves) = saves.as_deref().filter(|saves| saves.exists()) {
        snapshot(saves, &folder.join(SAVES), true).map_err(failed)?;
    }
    let tape = Tape::record(&folder.join(TAPE)).map_err(failed)?;
    let written = serde_json::to_vec_pretty(&about).map_err(|error| error.to_string())?;
    fs::write(folder.join(ABOUT), written).map_err(failed)?;
    println!("RUSTY_HOST recording={}", folder.display());
    Ok(SessionFolder {
        tape: Some(tape),
        persistence_root: saves,
        about,
        scratch: None,
    })
}

/// Opens the recording in `folder` for a replay by `now`.
pub(crate) fn replay(folder: &Path, now: &About) -> Result<SessionFolder, String> {
    let failed = |error: std::io::Error| format!("REPLAY: {}: {error}", folder.display());
    let about = fs::read(folder.join(ABOUT)).map_err(failed)?;
    let about: About =
        serde_json::from_slice(&about).map_err(|error| failed(std::io::Error::other(error)))?;
    for (what, recorded, now) in [
        ("product", &about.product, &now.product),
        ("system", &about.target, &now.target),
    ] {
        if recorded != now {
            println!("RUSTY_REPLAY the {what} is {now}; the recorded one was {recorded}");
        }
    }
    if about.engine != now.engine {
        println!("RUSTY_REPLAY the Engine is another one than recorded: expect differences");
    }
    let tape = Tape::replay(&folder.join(TAPE)).map_err(failed)?;
    let scratch = folder.join(format!("replay-{}", std::process::id()));
    let saves = folder.join(SAVES);
    if saves.exists() {
        snapshot(&saves, &scratch, true).map_err(failed)?;
    } else {
        fs::create_dir_all(&scratch).map_err(failed)?;
    }
    let scratch = fs::canonicalize(scratch).map_err(failed)?;
    Ok(SessionFolder {
        tape: Some(tape),
        persistence_root: Some(scratch.clone()),
        about,
        scratch: Some(scratch),
    })
}

/// The files of `from` in `to`. Saves are links: the Engine replaces a save
/// file whole, never in place, so a link keeps the bytes it was made of. The
/// UI page's storage is databases the web engine changes in place, so it is
/// copied, without the locks and sockets a killed Chromium leaves there.
fn snapshot(from: &Path, to: &Path, link: bool) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (kind, target) = (entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() {
            let link = link && entry.file_name() != UI_PROFILE;
            snapshot(&entry.path(), &target, link)?;
        } else if link {
            if fs::hard_link(entry.path(), &target).is_err() {
                fs::copy(entry.path(), &target)?;
            }
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn about(id: u64) -> About {
        About {
            product: "a-game".to_owned(),
            engine: None,
            target: "linux-x64".to_owned(),
            runtime_instance_id: id,
        }
    }

    #[test]
    fn a_replay_starts_from_the_saves_the_session_found_and_changes_none() {
        let root = tempfile::tempdir().unwrap();
        let saves = root.path().join("saves");
        fs::create_dir_all(saves.join("slots")).unwrap();
        fs::write(saves.join("slots/one"), b"before").unwrap();
        let folder = root.path().join("take");
        drop(record(&folder, Some(saves.clone()), about(7)).unwrap());
        // The session saves, as the Engine does.
        fs::write(saves.join("slots/new"), b"after").unwrap();
        fs::rename(saves.join("slots/new"), saves.join("slots/one")).unwrap();

        let replayed = replay(&folder, &about(9)).unwrap();
        assert_eq!(replayed.about.runtime_instance_id, 7);
        let own = replayed.persistence_root.clone().unwrap();
        assert_eq!(fs::read(own.join("slots/one")).unwrap(), b"before");
        assert_ne!(own, saves);
        drop(replayed);
        assert!(!own.exists());

        // The next start of the product is another session.
        drop(record(&folder, Some(saves), about(8)).unwrap());
        assert!(root.path().join("take-2").join(ABOUT).exists());
    }

    #[test]
    fn the_ui_pages_storage_is_written_in_place_and_shared_with_nobody() {
        let root = tempfile::tempdir().unwrap();
        let database = Path::new(UI_PROFILE).join("servo/reg.sqlite");
        let saves = root.path().join("saves");
        fs::create_dir_all(saves.join(&database).parent().unwrap()).unwrap();
        fs::write(saves.join(&database), b"before").unwrap();
        let folder = root.path().join("take");
        drop(record(&folder, Some(saves.clone()), about(7)).unwrap());
        fs::write(saves.join(&database), b"played").unwrap();

        let replayed = replay(&folder, &about(9)).unwrap();
        let own = replayed.persistence_root.clone().unwrap().join(&database);
        assert_eq!(fs::read(&own).unwrap(), b"before");
        fs::write(&own, b"replayed").unwrap();
        assert_eq!(fs::read(saves.join(&database)).unwrap(), b"played");
        let kept = folder.join(SAVES).join(&database);
        assert_eq!(fs::read(kept).unwrap(), b"before");
    }
}
