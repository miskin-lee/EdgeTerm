//! The local folders the Filer has shown, which is what the commands that
//! change this machine's file system may touch.
//!
//! Those commands take paths from the webview, and the Filer legitimately
//! browses anywhere, so a path on its own proves nothing. `local_list`
//! therefore records every folder it returns, and an entry may only be
//! created, renamed or removed inside one of them — the same rule
//! `TransferAccess` applies to the paths a native dialog picked.
//!
//! What this buys is smaller than it looks, and the difference matters when
//! deciding what else a boundary needs: the list is filled by a command the
//! page itself can call, so script running in the window can name a folder
//! first and act on it second. The check stops a path that was never shown —
//! a guess at `~/.ssh/id_ed25519`, a bug that built the wrong string, an
//! injection that only knows one command — not a page determined to reach a
//! folder it is willing to list. Making the list unforgeable would mean the
//! Filer could only walk down from folders a native dialog chose, which is
//! not how a file manager with a path box works.
//!
//! Folders are remembered, not files: an entry can appear or disappear
//! between two listings, and refusing a name the folder is about to hold
//! would be wrong. What the user was shown is the folder.
//!
//! Transfers are outside this scope on purpose. Their local end comes from
//! the system save/open dialog, from the app's own temp folder, or from a
//! dragged-in file, none of which the Filer has listed; requiring a shown
//! folder would refuse legitimate saves and drag-ins. Those commands
//! (`sftp_download` / `sftp_upload` and their directory forms, which also
//! serve FTP) instead require an absolute path with no `..`, using the same
//! [`checked_absolute`] helper as the rest of this module.

use std::path::{Component, Path, PathBuf};

use parking_lot::Mutex;

use crate::error::{AppError, Result};

/// Folders remembered at once. Browsing keeps adding to this, so the oldest
/// makes way; a long session's history fits many times over.
const MAX_DIRS: usize = 512;

#[derive(Default)]
pub struct LocalScope {
    /// Folders `local_list` has returned, in the order they were shown.
    dirs: Mutex<Vec<PathBuf>>,
}

impl LocalScope {
    /// Records a folder the Filer has just shown. `dir` is what `local_list`
    /// returned, already canonical, so the entries the Filer goes on to name
    /// resolve to the same folder here.
    ///
    /// Called for every listing, including one the page asked for on its own,
    /// which is why the module comment is careful about what this can and
    /// cannot stop.
    pub fn grant(&self, dir: &Path) {
        let mut dirs = self.dirs.lock();
        if dirs.iter().any(|known| known == dir) {
            return;
        }
        if dirs.len() == MAX_DIRS {
            dirs.remove(0);
        }
        dirs.push(dir.to_path_buf());
    }

    /// The path of an entry inside a folder the Filer has shown.
    ///
    /// This is the check for everything that creates, moves or removes a
    /// name: a new folder or file, a delete, either end of a rename. The
    /// entry itself need not exist yet, but the folder holding it must be one
    /// the user has been shown.
    pub fn require_entry(&self, path: &str) -> Result<()> {
        let path = checked_absolute(path)?;
        let Some(dir) = path.parent() else {
            return Err(AppError::new(format!("{} names no folder", path.display())));
        };
        self.require_shown(dir)?;
        // The string matched a folder the Filer listed, but that folder may
        // since have been replaced by a link. Resolve the parent now and
        // compare its real identity before the filesystem operation.
        match std::fs::canonicalize(dir).map(crate::fs_local::strip_verbatim_prefix) {
            Ok(real) if real == dir => Ok(()),
            Ok(real) => Err(AppError::new(format!(
                "the shown folder {} changed identity (now {}); open it again before continuing",
                dir.display(),
                real.display()
            ))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(AppError::new(format!(
                "cannot verify the shown folder {}: {error}",
                dir.display()
            ))),
        }
    }

    /// Whether an ordinary transfer's local endpoint is in a folder the
    /// Filer has actually shown. For uploads the entry itself must be a child
    /// of that folder; for downloads the target (which may not exist yet) is
    /// written directly into a shown folder. Directory downloads also name
    /// the destination folder selected by the user, so allow the exact dir.
    pub fn allows_transfer(&self, path: &str, write: bool) -> bool {
        let Ok(path) = checked_absolute(path) else {
            return false;
        };
        let dirs = self.dirs.lock();
        let parent_shown = path.parent().is_some_and(|parent| {
            dirs.iter().any(|dir| {
                dir == parent
                    && std::fs::canonicalize(dir)
                        .map(crate::fs_local::strip_verbatim_prefix)
                        .is_ok_and(|real| real == *dir)
            })
        });
        if write {
            parent_shown
                || dirs.iter().any(|dir| {
                    dir == &path
                        && std::fs::canonicalize(dir)
                            .map(crate::fs_local::strip_verbatim_prefix)
                            .is_ok_and(|real| real == *dir)
                })
        } else {
            parent_shown
        }
    }

    /// The path of a folder the Filer has shown, for an operation whose
    /// subject is the folder itself — where a drop is copied into.
    pub fn require_dir(&self, path: &str) -> Result<()> {
        let path = checked_absolute(path)?;
        self.require_shown(&path)?;
        match std::fs::canonicalize(&path).map(crate::fs_local::strip_verbatim_prefix) {
            Ok(real) if real == path => Ok(()),
            Ok(real) => Err(AppError::new(format!(
                "the shown folder {} changed identity (now {}); open it again before continuing",
                path.display(),
                real.display()
            ))),
            Err(error) => Err(AppError::new(format!(
                "cannot verify the shown folder {}: {error}",
                path.display()
            ))),
        }
    }

    fn require_shown(&self, dir: &Path) -> Result<()> {
        if self.dirs.lock().iter().any(|known| known == dir) {
            return Ok(());
        }
        Err(AppError::new(format!(
            "the Filer has not shown {}; open it first",
            dir.display()
        )))
    }
}

/// `path` as an absolute path with no `..` in it, or an error saying which
/// of the two it broke. Nothing is resolved against the file system: the
/// folder is compared to what `local_list` returned, which is canonical
/// already.
///
/// The same two rules guard every other webview-supplied local path (the
/// transfer dialog's picks, the data-file export/import), so they live here
/// once rather than in a copy per command module.
pub(crate) fn checked_absolute(path: &str) -> Result<PathBuf> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(AppError::new(format!(
            "{} is not an absolute path",
            path.display()
        )));
    }
    if path
        .components()
        .any(|component| component == Component::ParentDir)
    {
        return Err(AppError::new(format!(
            "{} must not contain '..'",
            path.display()
        )));
    }
    Ok(path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root(tag: &str) -> PathBuf {
        let raw =
            std::env::temp_dir().join(format!("edgeterm-scope-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&raw).unwrap();
        // Mirror what `local_list` stores: canonical, without the Windows
        // verbatim prefix and expanded past any 8.3 short name.
        crate::fs_local::strip_verbatim_prefix(std::fs::canonicalize(&raw).unwrap())
    }

    fn scope(showing: &[&Path]) -> LocalScope {
        let scope = LocalScope::default();
        for dir in showing {
            scope.grant(dir);
        }
        scope
    }

    #[test]
    fn an_entry_in_a_shown_folder_is_allowed() {
        let root = test_root("entry");
        let projects = root.join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        let scope = scope(&[&projects]);
        assert!(
            scope
                .require_entry(projects.join("report.txt").to_str().unwrap())
                .is_ok()
        );
        // A name the folder does not hold yet: a new file or folder.
        assert!(
            scope
                .require_entry(projects.join("src").to_str().unwrap())
                .is_ok()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_entry_beside_a_shown_folder_is_not() {
        let root = test_root("beside");
        let projects = root.join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        let scope = scope(&[&projects]);
        assert!(
            scope
                .require_entry(root.join("id_ed25519").to_str().unwrap())
                .is_err()
        );
        // A folder below the shown one is a different folder, and has not
        // been shown itself.
        assert!(
            scope
                .require_entry(projects.join("src").join("main.rs").to_str().unwrap())
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_shown_folder_is_its_own_scope() {
        let root = test_root("own");
        let projects = root.join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        let scope = LocalScope::default();
        scope.grant(&projects);
        assert!(scope.require_dir(projects.to_str().unwrap()).is_ok());
        assert!(scope.require_dir(root.to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_path_that_climbs_out_is_refused() {
        let root = test_root("climb");
        let projects = root.join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        let scope = scope(&[&projects]);
        let escaped = projects.join("..").join("..").join("id_ed25519");
        assert!(scope.require_entry(escaped.to_str().unwrap()).is_err());
        assert!(
            scope
                .require_dir(projects.join("..").to_str().unwrap())
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_verbatim_prefixes_match_the_paths_the_filer_showed() {
        let normalized =
            crate::fs_local::strip_verbatim_prefix(PathBuf::from(r"\\?\C:\Users\me\projects"));
        assert_eq!(normalized, PathBuf::from(r"C:\Users\me\projects"));
        let unc =
            crate::fs_local::strip_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\folder"));
        assert_eq!(unc, PathBuf::from(r"\\server\share\folder"));
    }

    #[test]
    fn a_relative_path_is_refused() {
        let root = test_root("relative");
        let projects = root.join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        let scope = scope(&[&projects]);
        assert!(scope.require_entry("projects/report.txt").is_err());
        assert!(scope.require_entry("").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_shown_again_keeps_one_entry() {
        let root = test_root("again");
        let projects = root.join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        let scope = LocalScope::default();
        {
            let dirs = scope.dirs.lock();
            assert!(dirs.is_empty());
        }
        for _ in 0..3 {
            scope.grant(&projects);
        }
        assert_eq!(scope.dirs.lock().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_oldest_folder_makes_way_once_the_list_is_full() {
        let root = test_root("oldest");
        let scope = LocalScope::default();
        let dir = |index: usize| root.join(index.to_string());
        for index in 0..=MAX_DIRS {
            let path = dir(index);
            std::fs::create_dir(&path).unwrap();
            scope.grant(&path);
        }
        assert_eq!(scope.dirs.lock().len(), MAX_DIRS);
        assert!(scope.require_dir(dir(0).to_str().unwrap()).is_err());
        assert!(scope.require_dir(dir(1).to_str().unwrap()).is_ok());
        assert!(scope.require_dir(dir(MAX_DIRS).to_str().unwrap()).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }
}
