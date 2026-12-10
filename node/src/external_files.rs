//! Where the node hands files to the external harnesses of a channel:
//! `$XDG_RUNTIME_DIR/tracon/external/<channel>/`, on the node's own host,
//! where a harness the operator runs beside the node reads them with its own
//! shell. Directories are 0700 and files 0600, so only the operator's user
//! reads them, and anything older than [`KEEP`] is pruned, at start and
//! every [`PRUNE_EVERY`].
//!
//! Without `XDG_RUNTIME_DIR` (a node in a container, a service with no
//! login session) there is no such place: [`channel_dir`] says why, and the
//! caller hands nothing.
//!
//! What lives here: `output/<run-id>/{stdout,stderr}`, a provider CLI's full
//! output (`provider_cli_run`).

use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a handed file is kept.
pub const KEEP: Duration = Duration::from_secs(24 * 60 * 60);
/// How often the node prunes what is past [`KEEP`].
pub const PRUNE_EVERY: Duration = Duration::from_secs(60 * 60);

/// `$XDG_RUNTIME_DIR/tracon/external`, if the node has a runtime directory.
pub fn root() -> Result<PathBuf, String> {
    root_in(std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from))
}

fn root_in(runtime: Option<PathBuf>) -> Result<PathBuf, String> {
    match runtime.filter(|dir| dir.is_absolute()) {
        Some(dir) => Ok(dir.join("tracon").join("external")),
        None => Err(
            "the node has no XDG_RUNTIME_DIR, so it has no place to hand files to external \
             harnesses"
                .into(),
        ),
    }
}

/// Whether `channel` is safe as one path component.
fn component_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'))
}

/// `<root>/<channel>/<parts...>`, made (0700 at each level the node makes).
pub fn dir(root: &Path, channel: &str, parts: &[&str]) -> Result<PathBuf, String> {
    if !component_ok(channel) || !parts.iter().all(|p| component_ok(p)) {
        return Err(format!("{channel:?} cannot name a directory"));
    }
    let mut path = root.join(channel);
    for part in parts {
        path.push(part);
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    // `recursive` leaves directories that existed as they were: every one
    // the node names here is the operator's user's alone.
    let mut at = root.join(channel);
    let mut owned = vec![root.to_path_buf(), at.clone()];
    for part in parts {
        at.push(part);
        owned.push(at.clone());
    }
    for dir in owned {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    Ok(path)
}

/// Copy `from` to `to` as a new file only the operator's user reads.
pub fn hand(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut source = std::fs::File::open(from)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)?;
    std::io::copy(&mut source, &mut file)?;
    Ok(())
}

/// Remove what under `root` was last changed more than `keep` ago: files,
/// then directories left empty. Returns how many entries went.
pub fn prune(root: &Path, keep: Duration) -> usize {
    let now = std::time::SystemTime::now();
    let old = |path: &Path| {
        std::fs::symlink_metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > keep)
    };
    fn walk(dir: &Path, old: &dyn Fn(&Path) -> bool, removed: &mut usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                walk(&path, old, removed);
                // Gone only once empty; a directory's time moves when an
                // entry in it goes, so emptiness decides, not age.
                if std::fs::remove_dir(&path).is_ok() {
                    *removed += 1;
                }
            } else if old(&path) && std::fs::remove_file(&path).is_ok() {
                *removed += 1;
            }
        }
    }
    let mut removed = 0;
    walk(root, &old, &mut removed);
    removed
}

/// Prune at start and every [`PRUNE_EVERY`] after, for as long as the node
/// runs.
pub async fn run() {
    loop {
        if let Ok(root) = root() {
            let removed = tokio::task::spawn_blocking(move || prune(&root, KEEP))
                .await
                .unwrap_or(0);
            if removed > 0 {
                tracing::debug!(removed, "pruned files handed to external harnesses");
            }
        }
        tokio::time::sleep(PRUNE_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_runtime_directory_there_is_no_place() {
        assert!(root_in(None).unwrap_err().contains("XDG_RUNTIME_DIR"));
        assert!(root_in(Some("relative".into())).is_err());
        assert_eq!(
            root_in(Some("/run/user/1000".into())).unwrap(),
            Path::new("/run/user/1000/tracon/external")
        );
    }

    #[test]
    fn a_channel_directory_is_the_users_alone_and_names_stay_inside() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("tracon/external");
        let made = dir(&root, "personal", &["output", "run1"]).unwrap();
        assert_eq!(made, root.join("personal/output/run1"));
        for d in [&root, &root.join("personal"), &made] {
            let mode = std::fs::metadata(d).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", d.display());
        }
        for bad in ["..", "a/b", "", "."] {
            assert!(dir(&root, bad, &[]).is_err(), "{bad}");
            assert!(dir(&root, "ok", &[bad]).is_err(), "{bad}");
        }
        let from = tmp.path().join("src");
        std::fs::write(&from, "hello").unwrap();
        hand(&from, &made.join("stdout")).unwrap();
        let mode = std::fs::metadata(made.join("stdout"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(
            std::fs::read_to_string(made.join("stdout")).unwrap(),
            "hello"
        );
    }

    #[test]
    fn what_is_past_its_day_is_pruned() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let old = dir(root, "c", &["output", "old"]).unwrap();
        let new = dir(root, "c", &["output", "new"]).unwrap();
        std::fs::write(old.join("stdout"), "x").unwrap();
        std::fs::write(new.join("stdout"), "y").unwrap();
        let past = std::time::SystemTime::now() - Duration::from_secs(25 * 60 * 60);
        std::fs::File::options()
            .write(true)
            .open(old.join("stdout"))
            .unwrap()
            .set_modified(past)
            .unwrap();
        assert_eq!(
            prune(root, KEEP),
            2,
            "the file and its emptied run directory"
        );
        assert!(!old.exists());
        assert!(new.join("stdout").exists());
    }
}
