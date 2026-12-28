//! The only local files the ZMODEM / XMODEM commands may touch.
//!
//! Those commands take paths from the webview, so `pick_transfer_path` opens
//! the native dialog, remembers the files the user chose, and everything else
//! is refused. A compromised webview can still call the streaming commands,
//! but it cannot make the dialog choose on the user's behalf.

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;

use crate::error::{AppError, Result};
use crate::local_scope::checked_absolute;

/// How many picks are remembered per run. A long session with many transfers
/// must not grow this without bound; the oldest pick makes way.
const MAX_PICKS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferKind {
    Read,
    Write,
}

#[derive(Clone, Debug)]
struct Grant {
    path: PathBuf,
    kind: TransferKind,
    /// A picked folder covers descendants for reads and the directory tree
    /// created beneath it for writes. A picked file remains exact-path only.
    recursive: bool,
}

#[derive(Clone, Default)]
pub struct TransferAccess {
    picked: Arc<Mutex<Vec<Grant>>>,
}

impl TransferAccess {
    /// Records a file the user picked for reading or an exact save target.
    pub fn grant(&self, path: PathBuf, kind: TransferKind) {
        self.insert(Grant {
            path,
            kind,
            recursive: false,
        });
    }

    /// Records a folder chosen in a native dialog or dropped onto the window.
    pub fn grant_directory(&self, path: PathBuf, kind: TransferKind) {
        self.insert(Grant {
            path,
            kind,
            recursive: true,
        });
    }

    fn insert(&self, grant: Grant) {
        let mut picked = self.picked.lock();
        if let Some(existing) = picked
            .iter_mut()
            .find(|known| known.path == grant.path && known.kind == grant.kind)
        {
            existing.recursive |= grant.recursive;
            return;
        }
        if picked.len() == MAX_PICKS {
            picked.remove(0);
        }
        picked.push(grant);
    }

    /// Native drag-and-drop paths are also user selections. The OS exposes
    /// the paths only after the drop; classify each without following links.
    pub fn grant_dropped(&self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            if std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir()) {
                // A dropped folder may be uploaded and may also be the target
                // of a download dropped back into the Filer.
                self.grant_directory(path.clone(), TransferKind::Read);
                self.grant_directory(path, TransferKind::Write);
            } else {
                self.grant(path, TransferKind::Read);
            }
        }
    }

    /// The path, when the user picked exactly it; an error otherwise.
    ///
    /// Matching is exact on purpose: a whole directory would hand out every
    /// file beside the one the user picked.
    pub fn require(&self, path: &str, kind: TransferKind) -> Result<PathBuf> {
        let path = checked_absolute(path).map_err(|error| {
            AppError::new(format!(
                "a transfer may only use a path chosen in the file dialog: {error}"
            ))
        })?;
        if self
            .picked
            .lock()
            .iter()
            .any(|known| known.path == path && known.kind == kind)
        {
            return Ok(path);
        }
        Err(AppError::new(
            "a transfer may only use a path chosen in the file dialog",
        ))
    }

    /// A file/folder used by an ordinary SFTP/FTP transfer. Unlike the
    /// streaming protocol `require`, a directory picked for a recursive
    /// transfer also authorizes the entries beneath it. The grant still
    /// comes from a native dialog, a drag already accepted by the Filer, or
    /// an application-created temporary path — never from a bare IPC string.
    pub fn require_transfer(&self, path: &str, kind: TransferKind) -> Result<PathBuf> {
        let path = checked_absolute(path)?;
        let known = self.picked.lock().clone();
        let chosen = known.iter().any(|grant| {
            if grant.kind != kind {
                return false;
            }
            if grant.path == path {
                return true;
            }
            // A file grant is exact. A folder grant covers its descendants;
            // for writes that includes directories the recursive download
            // creates below the selected destination.
            grant.recursive && path.starts_with(&grant.path)
        });
        if !chosen {
            return Err(AppError::new(
                "a transfer may only use a file or folder chosen in the file dialog",
            ));
        }
        // For an existing path, never follow a final symbolic link. Parent
        // directory reparse/link races are checked again by the file layer.
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => Err(AppError::new(
                "refusing to transfer through a local symbolic link",
            )),
            Ok(_) => Ok(path),
            Err(error)
                if kind == TransferKind::Write && error.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok(path)
            }
            Err(error) => Err(error.into()),
        }
    }
}
