//! Helpers shared by the SFTP and FTP folder transfers: local path safety
//! checks, the metadata-only plan for uploading a local tree, the throttled
//! progress reporter, and the cancel flag a transfer polls between chunks.
//!
//! Neither backend loads file contents here. Both keep copying bytes through
//! their own fixed 1 MiB buffer one file at a time; this module only decides
//! *which* files and folders take part and where they land.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use super::{ProgressSink, TransferProgress, join_remote};
use crate::error::{AppError, Result};

const TRANSFER_PROGRESS_INTERVAL: Duration = Duration::from_millis(50);

/// Joins a remote item name onto a local parent directory, refusing anything
/// that could leave that directory. Remote listings are untrusted input: a
/// server can return `..`, absolute paths, or names containing separators.
pub fn safe_local_child(parent: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty()
        || name
            .chars()
            .any(|character| matches!(character, '/' | '\\' | '\0'))
    {
        return Err(AppError::new(format!(
            "remote item has an unsafe local filename: {name:?}"
        )));
    }

    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(parent.join(name)),
        _ => Err(AppError::new(format!(
            "remote item has an unsafe local filename: {name:?}"
        ))),
    }
}

/// Creates a local directory when it is missing, accepts an existing real
/// directory (so downloads can merge into it), and refuses to write through a
/// symlink or on top of a file.
pub fn ensure_local_directory(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(AppError::new(format!(
            "refusing to download through local symlink: {}",
            path.display()
        ))),
        Ok(metadata) if !metadata.is_dir() => Err(AppError::new(format!(
            "local path is not a folder: {}",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(path)?;
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

/// A download may create or replace a regular file, but never a symlink (the
/// write would follow it somewhere else) or a directory.
pub fn validate_local_file_target(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(AppError::new(format!(
            "refusing to replace local symlink: {}",
            path.display()
        ))),
        Ok(metadata) if !metadata.is_file() => Err(AppError::new(format!(
            "local path is not a regular file: {}",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// A staging path next to `target`, never the target itself. The unique suffix
/// prevents a concurrent transfer or another local user's pre-created file
/// from being followed.
pub fn temporary_target(target: &Path) -> Result<PathBuf> {
    let parent = target.parent().filter(|path| !path.as_os_str().is_empty());
    let Some(parent) = parent else {
        return Err(AppError::new(format!(
            "transfer target has no parent folder: {}",
            target.display()
        )));
    };
    let name = target
        .file_name()
        .ok_or_else(|| AppError::new(format!("invalid transfer target: {}", target.display())))?
        .to_string_lossy();
    Ok(parent.join(format!(
        ".{name}.edgeterm-{}-{}.part",
        std::process::id(),
        uuid::Uuid::new_v4()
    )))
}

/// Commits a completed local download without ever truncating the previous
/// file. An existing regular file is moved aside first and restored if the
/// final rename fails. The caller removes the backup only after success.
pub struct LocalCommit {
    target: PathBuf,
    backup: PathBuf,
    moved_old: bool,
    committed: bool,
}

impl LocalCommit {
    pub fn new(target: &Path) -> Self {
        Self {
            target: target.to_path_buf(),
            backup: backup_path(target),
            moved_old: false,
            committed: false,
        }
    }

    pub fn commit(&mut self, temporary: &Path, target: &Path) -> Result<()> {
        validate_local_file_target(target)?;
        if target.exists() {
            std::fs::rename(target, &self.backup)?;
            self.moved_old = true;
        }
        if let Err(error) = std::fs::rename(temporary, target) {
            self.restore();
            return Err(error.into());
        }
        self.committed = true;
        if self.moved_old && std::fs::remove_file(&self.backup).is_ok() {
            self.moved_old = false;
        }
        Ok(())
    }

    fn restore(&mut self) {
        if self.moved_old
            && !self.target.exists()
            && std::fs::rename(&self.backup, &self.target).is_ok()
        {
            self.moved_old = false;
        }
    }
}

impl Drop for LocalCommit {
    fn drop(&mut self) {
        if self.committed {
            if self.moved_old
                && let Err(error) = std::fs::remove_file(&self.backup)
            {
                crate::log_error!(
                    "EdgeTerm: could not remove transfer backup {}: {error}",
                    self.backup.display()
                );
            }
        } else {
            // If restoration fails, keep the backup. Deleting it here would
            // turn a recoverable rename error into actual data loss.
            self.restore();
        }
    }
}

fn backup_path(target: &Path) -> PathBuf {
    target.with_file_name(format!(
        ".{}.edgeterm-{}-{}.bak",
        target.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        uuid::Uuid::new_v4()
    ))
}

/// Creates a remote staging name in the destination directory. Remote servers
/// accept POSIX paths here; the suffix is only a filename component.
pub fn remote_temporary_target(target: &str) -> Result<String> {
    let trimmed = target.trim_end_matches('/');
    let Some((parent, name)) = trimmed.rsplit_once('/') else {
        return Err(AppError::new(format!(
            "remote target has no parent directory: {target}"
        )));
    };
    if name.is_empty() || matches!(name, "." | "..") {
        return Err(AppError::new(format!("invalid remote target: {target}")));
    }
    let parent = if parent.is_empty() { "/" } else { parent };
    Ok(join_remote(
        parent,
        &format!(".{name}.edgeterm-{}.part", uuid::Uuid::new_v4()),
    ))
}

pub fn remote_backup_target(temporary: &str) -> String {
    format!("{temporary}.bak")
}

/// Path spellings that must not be recursively deleted because they name
/// the remote root/current directory or climb through `..` without a stable
/// absolute identity. Repeated slashes and `.` components must not bypass the
/// guard. A relative plain name is still an ordinary folder; callers that can
/// canonicalize should do so as well, since this lexical check cannot know
/// the server's current directory.
pub fn is_remote_filesystem_root(path: &str) -> bool {
    if path.is_empty() || path.contains('\0') {
        return path.is_empty();
    }
    let absolute = path.starts_with('/');
    let mut depth = 0_i32;
    let mut has_parent = false;
    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                depth -= 1;
                has_parent = true;
            }
            _ => depth += 1,
        }
    }
    if absolute {
        depth <= 0
    } else {
        // `.`, `..`, `foo/..` and `../foo` all depend on the connection's
        // current directory or can escape the tree the user was shown.
        depth <= 0 || has_parent
    }
}

/// One regular file inside a folder upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadJob {
    pub local: PathBuf,
    pub remote: String,
    pub size: u64,
}

/// Everything a folder upload needs to know before the first byte is sent.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct UploadPlan {
    /// Remote directories to create, parents before children. The first entry
    /// is the destination root itself.
    pub directories: Vec<String>,
    pub files: Vec<UploadJob>,
    pub total: u64,
}

/// Walks a local folder and maps every regular file and sub-folder onto the
/// remote destination. Symlinked files are uploaded as the file they point
/// at; symlinked directories are skipped so a link back to an ancestor can
/// never turn the walk into an endless loop.
pub fn plan_local_upload(local_root: &Path, remote_root: &str) -> Result<UploadPlan> {
    let root_metadata = std::fs::metadata(local_root)?;
    if !root_metadata.is_dir() {
        return Err(AppError::new(format!(
            "local path is not a folder: {}",
            local_root.display()
        )));
    }

    let mut plan = UploadPlan {
        directories: vec![remote_root.to_string()],
        ..UploadPlan::default()
    };
    let mut pending = vec![(local_root.to_path_buf(), remote_root.to_string())];

    while let Some((local_dir, remote_dir)) = pending.pop() {
        let mut children: Vec<_> =
            std::fs::read_dir(&local_dir)?.collect::<std::io::Result<_>>()?;
        children.sort_by_key(|entry| entry.file_name());

        for child in children {
            let name = child.file_name();
            let Some(name) = name.to_str() else {
                return Err(AppError::new(format!(
                    "local file name is not valid Unicode: {}",
                    child.path().display()
                )));
            };
            if name.contains('/') || name.contains('\\') {
                return Err(AppError::new(format!(
                    "local file name cannot be sent to the server: {name:?}"
                )));
            }

            let link_metadata = child.metadata()?;
            let is_symlink = link_metadata.file_type().is_symlink();
            // `metadata` follows the link so a symlinked file is uploaded as
            // its target; a dangling link is simply skipped.
            let metadata = if is_symlink {
                match std::fs::metadata(child.path()) {
                    Ok(metadata) => metadata,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.into()),
                }
            } else {
                link_metadata
            };

            let remote_child = join_remote(&remote_dir, name);
            if metadata.is_dir() {
                if is_symlink {
                    continue;
                }
                plan.directories.push(remote_child.clone());
                pending.push((child.path(), remote_child));
            } else if metadata.is_file() {
                plan.total = plan.total.checked_add(metadata.len()).ok_or_else(|| {
                    AppError::new("local folder is too large to report transfer progress")
                })?;
                plan.files.push(UploadJob {
                    local: child.path(),
                    remote: remote_child,
                    size: metadata.len(),
                });
            }
            // Sockets, FIFOs, and devices have no meaningful remote
            // representation and are skipped.
        }
    }

    Ok(plan)
}

/// Emits aggregate progress for a multi-file transfer: 0 at the start, at
/// most one update every 50 ms while copying, and the final byte count at
/// the end.
pub struct ProgressReporter<'a> {
    progress: &'a dyn ProgressSink,
    total: u64,
    last_report: Instant,
}

impl<'a> ProgressReporter<'a> {
    pub fn begin(progress: &'a dyn ProgressSink, total: u64) -> Self {
        progress.send(TransferProgress {
            transferred: 0,
            total,
        });
        Self {
            progress,
            total,
            last_report: Instant::now(),
        }
    }

    pub fn update(&mut self, transferred: u64) {
        if self.last_report.elapsed() < TRANSFER_PROGRESS_INTERVAL {
            return;
        }
        self.progress.send(TransferProgress {
            transferred,
            total: self.total,
        });
        self.last_report = Instant::now();
    }

    pub fn finish(self, transferred: u64) {
        self.progress.send(TransferProgress {
            transferred,
            total: self.total,
        });
    }
}

/// What a cancelled transfer ends with, in the error the command returns.
pub const TRANSFER_CANCELLED: &str = "transfer cancelled";

/// A transfer's cancel flag: cloned into its request and polled between
/// chunks, so a cancel takes effect within one 1 MiB read. Raised through
/// `Transfers::cancel`; a request nobody can cancel gets a fresh one that
/// is never raised.
#[derive(Clone, Default)]
pub struct CancelFlag {
    raised: Arc<AtomicBool>,
    parent: Option<Arc<CancelFlag>>,
}

impl CancelFlag {
    pub fn cancel(&self) {
        self.raised.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.raised.load(Ordering::Relaxed)
            || self
                .parent
                .as_ref()
                .is_some_and(|parent| parent.is_cancelled())
    }

    /// Follows a session-level cancellation source in addition to this
    /// transfer's own flag. No relay thread is needed.
    pub fn with_parent(mut self, parent: Arc<CancelFlag>) -> Self {
        self.parent = Some(parent);
        self
    }

    /// Ok while the transfer may go on, otherwise the error it ends with.
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(AppError::cancelled(TRANSFER_CANCELLED))
        } else {
            Ok(())
        }
    }

    /// `check` for the byte-copy loops, which speak `io::Error`.
    pub fn check_io(&self) -> std::io::Result<()> {
        if self.is_cancelled() {
            Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                TRANSFER_CANCELLED,
            ))
        } else {
            Ok(())
        }
    }
}

/// The transfers in flight, by the id the front end gave them, so that a
/// `cancel_transfer` command can reach the one the user gave up on.
#[derive(Default)]
pub struct Transfers {
    flags: Mutex<HashMap<String, CancelFlag>>,
}

impl Transfers {
    /// Registers transfer `id` for as long as the returned guard lives; with
    /// no id the guard just carries a flag nothing can raise. A cancel that
    /// arrived first is honoured: its flag comes back already raised.
    pub fn begin(&self, id: Option<String>) -> ActiveTransfer<'_> {
        let flag = match &id {
            Some(id) => self.flags.lock().entry(id.clone()).or_default().clone(),
            None => CancelFlag::default(),
        };
        ActiveTransfer {
            transfers: self,
            id,
            flag,
        }
    }

    /// Raises transfer `id`'s flag. The cancel is a separate invoke from the
    /// transfer and can overtake it, so an unknown id gets a raised flag
    /// waiting for `begin`. One that arrives after the transfer finished
    /// leaves a stray entry behind; the front end only cancels a transfer
    /// whose promise is still pending, which keeps that to a race of one
    /// round trip.
    pub fn cancel(&self, id: &str) {
        self.flags
            .lock()
            .entry(id.to_string())
            .or_default()
            .cancel();
    }
}

/// A registered transfer; dropping it forgets the id (see `Transfers`).
pub struct ActiveTransfer<'a> {
    transfers: &'a Transfers,
    id: Option<String>,
    flag: CancelFlag,
}

impl ActiveTransfer<'_> {
    pub fn flag(&self) -> CancelFlag {
        self.flag.clone()
    }
}

impl Drop for ActiveTransfer<'_> {
    fn drop(&mut self) {
        if let Some(id) = &self.id {
            self.transfers.flags.lock().remove(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CancelFlag, LocalCommit, Transfers, ensure_local_directory, plan_local_upload,
        safe_local_child, temporary_target, validate_local_file_target,
    };
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("edgeterm-transfer-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        // Use the canonical path so comparisons with `canonicalize` match even
        // when the platform temp directory uses an 8.3 short name.
        std::fs::canonicalize(&dir).unwrap_or(dir)
    }

    #[test]
    fn a_child_cancel_flag_follows_its_own_source_and_the_session() {
        let session = Arc::new(CancelFlag::default());
        let transfer = CancelFlag::default().with_parent(Arc::clone(&session));
        assert!(!transfer.is_cancelled());
        session.cancel();
        assert!(transfer.is_cancelled());
        assert!(transfer.check().is_err());

        let own = CancelFlag::default();
        let child = own.clone().with_parent(session);
        own.cancel();
        assert!(child.is_cancelled());
    }

    #[test]
    fn folder_download_keeps_remote_names_inside_the_local_root() {
        let root = Path::new("download-root");
        assert_eq!(
            safe_local_child(root, "中文目录").unwrap(),
            root.join("中文目录")
        );
        for unsafe_name in ["", ".", "..", "../escape", "/absolute", "a/b", "a\\b"] {
            assert!(
                safe_local_child(root, unsafe_name).is_err(),
                "{unsafe_name:?} must not escape the selected download folder"
            );
        }
    }

    #[test]
    fn local_targets_reject_symlinks_and_type_mismatches() {
        let dir = temp_dir("targets");
        let file = dir.join("file.txt");
        std::fs::write(&file, b"x").unwrap();
        let folder = dir.join("folder");
        std::fs::create_dir(&folder).unwrap();

        assert!(validate_local_file_target(&file).is_ok());
        assert!(validate_local_file_target(&dir.join("missing")).is_ok());
        assert!(validate_local_file_target(&folder).is_err());

        assert!(ensure_local_directory(&folder).is_ok());
        assert!(ensure_local_directory(&file).is_err());
        let created = dir.join("created");
        assert!(ensure_local_directory(&created).is_ok());
        assert!(created.is_dir());

        #[cfg(unix)]
        {
            let link = dir.join("link");
            std::os::unix::fs::symlink(&folder, &link).unwrap();
            assert!(ensure_local_directory(&link).is_err());
            assert!(validate_local_file_target(&link).is_err());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_staging_failure_leaves_the_existing_download_untouched() {
        let dir = temp_dir("atomic-download");
        let target = dir.join("report.txt");
        std::fs::write(&target, b"previous complete file").unwrap();

        // This is the pre-write validation both backends now perform. Any
        // error before the temporary file is created cannot truncate target.
        validate_local_file_target(&target).unwrap();
        let temporary = temporary_target(&target).unwrap();
        assert!(!temporary.exists());
        drop(temporary);

        assert_eq!(std::fs::read(&target).unwrap(), b"previous complete file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_replaces_the_old_file_and_a_dropped_commit_restores_it() {
        let dir = temp_dir("atomic-commit");
        let target = dir.join("report.txt");
        let temporary = temporary_target(&target).unwrap();
        std::fs::write(&target, b"old").unwrap();
        std::fs::write(&temporary, b"new").unwrap();

        let mut commit = LocalCommit::new(&target);
        commit.commit(&temporary, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        drop(commit);
        assert_eq!(std::fs::read(&target).unwrap(), b"new");

        let temporary = temporary_target(&target).unwrap();
        std::fs::write(&temporary, b"third").unwrap();
        let commit = LocalCommit::new(&target);
        drop(commit);
        assert_eq!(std::fs::read(&target).unwrap(), b"new");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upload_plan_mirrors_the_local_tree_onto_the_remote_root() {
        let dir = temp_dir("plan");
        let source = dir.join("project");
        std::fs::create_dir_all(source.join("src/nested")).unwrap();
        std::fs::create_dir_all(source.join("empty")).unwrap();
        std::fs::write(source.join("README.md"), b"hello").unwrap();
        std::fs::write(source.join("src/main.rs"), vec![0; 300]).unwrap();
        std::fs::write(source.join("src/nested/deep.txt"), b"abc").unwrap();

        let plan = plan_local_upload(&source, "/srv/project").unwrap();

        assert_eq!(plan.total, 5 + 300 + 3);
        assert_eq!(plan.directories[0], "/srv/project");
        for directory in [
            "/srv/project/src",
            "/srv/project/src/nested",
            "/srv/project/empty",
        ] {
            let position = plan
                .directories
                .iter()
                .position(|path| path == directory)
                .unwrap_or_else(|| panic!("{directory} missing from plan"));
            if let Some(parent) = Path::new(directory).parent() {
                let parent = parent.to_string_lossy();
                let parent_position = plan
                    .directories
                    .iter()
                    .position(|path| path == parent.as_ref())
                    .expect("parent is planned");
                assert!(parent_position < position, "parents are created first");
            }
        }

        let mut remotes: Vec<_> = plan.files.iter().map(|job| job.remote.as_str()).collect();
        remotes.sort();
        assert_eq!(
            remotes,
            [
                "/srv/project/README.md",
                "/srv/project/src/main.rs",
                "/srv/project/src/nested/deep.txt",
            ]
        );
        let main = plan
            .files
            .iter()
            .find(|job| job.remote == "/srv/project/src/main.rs")
            .unwrap();
        assert_eq!(main.local, source.join("src/main.rs"));
        assert_eq!(main.size, 300);

        assert!(plan_local_upload(&source.join("README.md"), "/srv/x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn upload_plan_follows_file_links_but_skips_directory_links() {
        let dir = temp_dir("links");
        let source = dir.join("tree");
        std::fs::create_dir_all(source.join("real")).unwrap();
        std::fs::write(source.join("real/data.bin"), vec![1; 10]).unwrap();
        std::os::unix::fs::symlink(source.join("real/data.bin"), source.join("alias.bin")).unwrap();
        std::os::unix::fs::symlink(&source, source.join("loop")).unwrap();
        std::os::unix::fs::symlink(source.join("missing"), source.join("dangling")).unwrap();

        let plan = plan_local_upload(&source, "/up").unwrap();

        assert_eq!(plan.directories, ["/up", "/up/real"]);
        let mut remotes: Vec<_> = plan.files.iter().map(|job| job.remote.as_str()).collect();
        remotes.sort();
        assert_eq!(remotes, ["/up/alias.bin", "/up/real/data.bin"]);
        assert_eq!(plan.total, 20);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancel_that_overtakes_its_transfer_is_kept_for_it() {
        let transfers = Transfers::default();
        transfers.cancel("t1");

        let active = transfers.begin(Some("t1".into()));
        assert!(active.flag().is_cancelled());
        assert!(active.flag().check().is_err());

        drop(active);
        assert!(
            transfers.flags.lock().is_empty(),
            "a finished transfer is forgotten"
        );
    }

    #[test]
    fn a_running_transfer_is_cancelled_by_id_and_an_anonymous_one_never() {
        let transfers = Transfers::default();
        let active = transfers.begin(Some("t2".into()));
        let flag = active.flag();
        assert!(flag.check().is_ok() && flag.check_io().is_ok());

        transfers.cancel("t2");
        assert!(flag.is_cancelled());
        assert_eq!(
            flag.check_io().unwrap_err().kind(),
            std::io::ErrorKind::Interrupted
        );

        let anonymous = transfers.begin(None);
        transfers.cancel("t2");
        assert!(!anonymous.flag().is_cancelled());
        assert_eq!(transfers.flags.lock().len(), 1);
    }
}
