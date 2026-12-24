//! `--record` and `--replay`: a session's folder (docs/replay.md). It holds
//! the tape, the saves as the session found them, and what was recorded.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use runtime_replay::Tape;
use serde::{Deserialize, Serialize};

const TAPE: &str = "session.jsonl.zst";
const ABOUT: &str = "recording.json";
const SAVES: &str = "persistence";
/// Where the window's web engine keeps the UI page's storage, in the saves.
pub(crate) const UI_PROFILE: &str = "desktop-ui";
/// Where a product that leaves recording on keeps its sessions, in the saves.
const KEPT: &str = "play-recordings";
/// Such a session takes the digest of one update in so many. It is for a
/// replay to notice that it drifts, and a crowd's poses cost 0.3 ms each time.
const COMPARED: u64 = 16;

/// What was recorded, for a replay and for who reads it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct About {
    pub product: String,
    /// The product's version, with the commit it was built from.
    #[serde(default)]
    pub build: Option<String>,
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

/// Starts the recording of a product that leaves it on, in a folder named
/// after the time, and clears away all but the newest `keep` sessions.
pub(crate) fn record_kept(
    saves: PathBuf,
    keep: usize,
    about: About,
) -> Result<SessionFolder, String> {
    let kept = saves.join(KEPT);
    let mut session = record(&kept.join(utc(SystemTime::now())), Some(saves), about)?;
    if let Some(tape) = &mut session.tape {
        tape.compare_one_in(COMPARED);
    }
    // Beside the start: a session holds on to a whole set of saves.
    std::thread::spawn(move || {
        if let Err(error) = clear(&kept, keep) {
            eprintln!("RUSTY_HOST clearing {}: {error}", kept.display());
        }
    });
    Ok(session)
}

/// Removes all but the newest `keep` sessions, whose names sort by time.
fn clear(kept: &Path, keep: usize) -> std::io::Result<()> {
    let mut sessions = fs::read_dir(kept)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?;
    sessions.sort();
    let old = sessions.len().saturating_sub(keep);
    // One that cannot go, open somewhere, holds up none of the others.
    (sessions[..old].iter().map(fs::remove_dir_all)).fold(Ok(()), Result::and)
}

/// `2026-12-24T20-15-03Z`: a file name on every system.
fn utc(time: SystemTime) -> String {
    let seconds = (time.duration_since(UNIX_EPOCH)).map_or(0, |since| since.as_secs());
    let (days, second) = (seconds / 86_400, seconds % 86_400);
    // Howard Hinnant's civil_from_days, years that begin in March.
    let day = days + 719_468;
    let (era, day) = (day / 146_097, day % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = era * 400 + year + u64::from(month <= 2);
    let (hour, minute, second) = (second / 3_600, second / 60 % 60, second % 60);
    format!("{year:04}-{month:02}-{date:02}T{hour:02}-{minute:02}-{second:02}Z")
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
    let name = |name: &Option<String>| name.clone().unwrap_or_else(|| "unknown".to_owned());
    for (what, recorded, now) in [
        ("build", &about.build, &now.build),
        ("Engine", &about.engine, &now.engine),
    ] {
        if recorded != now {
            let (recorded, now) = (name(recorded), name(now));
            println!("RUSTY_REPLAY the {what} is {now}; the recorded one was {recorded}: expect differences");
        }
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
        if entry.file_name() == KEPT {
            continue;
        }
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
            build: None,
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

    #[test]
    fn the_newest_sessions_are_kept_and_none_holds_another() {
        let root = tempfile::tempdir().unwrap();
        let saves = root.path().join("saves");
        let kept = saves.join(KEPT);
        for old in ["2026-01-02T00-00-00Z", "2026-01-03T00-00-00Z"] {
            fs::create_dir_all(kept.join(old).join(SAVES)).unwrap();
        }
        fs::write(saves.join("slot"), b"save").unwrap();
        let session = record_kept(saves.clone(), 9, about(7)).unwrap();
        assert_eq!(session.persistence_root, Some(saves));
        clear(&kept, 2).unwrap();

        let mut left = fs::read_dir(&kept)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        left.sort();
        assert_eq!(left.len(), 2);
        assert!(left[0].ends_with("2026-01-03T00-00-00Z"));
        assert!(left[1].join(SAVES).join("slot").exists());
        assert!(!left[1].join(SAVES).join(KEPT).exists());
    }

    #[test]
    fn a_session_is_named_after_its_start() {
        let at = |seconds| utc(UNIX_EPOCH + std::time::Duration::from_secs(seconds));
        assert_eq!(at(0), "1970-01-01T00-00-00Z");
        assert_eq!(at(951_827_696), "2000-02-29T12-34-56Z");
        assert_eq!(at(1_798_761_599), "2026-12-31T23-59-59Z");
    }
}
