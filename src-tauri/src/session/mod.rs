pub mod auth;
pub mod cwd;
pub mod encoding;
pub mod ftp;
pub mod local;
pub mod locale;
pub mod recording;
pub mod serial;
pub mod ssh;
pub mod telnet;
pub mod transfer;

use std::collections::HashMap;

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use encoding_rs::Encoding;
use parking_lot::Mutex;
use serde::Serialize;
use tauri::{ipc::Channel, AppHandle, Emitter};
use tokio::sync::{mpsc, oneshot};

use self::recording::Recorder;
use self::transfer::CancelFlag;
use crate::error::{AppError, Result};
use crate::model::{
    DirListing, FileEntry, FileProperties, SessionInfo, SessionKind, SessionProfile,
};

pub const EVENT_OUTPUT: &str = "session:output";
pub const EVENT_STATE: &str = "session:state";

pub const DEFAULT_COLS: u16 = 80;
pub const DEFAULT_ROWS: u16 = 24;

/// Clamps terminal dimensions to xterm.js and Win32 ConPTY `COORD` bounds
/// (`2..=i16::MAX` columns, `1..=i16::MAX` rows).
pub fn clamp_terminal_size(cols: u16, rows: u16) -> (u16, u16) {
    let max = i16::MAX as u16;
    (cols.clamp(2, max), rows.clamp(1, max))
}

/// Resolves the initial PTY / terminal dimensions for `open_session`, falling
/// back to `80x24` when the pane has not been measured yet.
pub fn initial_terminal_size(cols: Option<u16>, rows: Option<u16>) -> (u16, u16) {
    match (cols, rows) {
        (Some(cols), Some(rows)) if cols > 0 && rows > 0 => clamp_terminal_size(cols, rows),
        _ => (DEFAULT_COLS, DEFAULT_ROWS),
    }
}

pub enum SftpRequest {
    Home,
    List {
        path: String,
    },
    Stat {
        path: String,
    },
    SetPermissions {
        path: String,
        mode: u32,
    },
    Mkdir {
        path: String,
    },
    /// Creates an empty file, refusing to touch one that already exists.
    CreateFile {
        path: String,
    },
    Remove {
        path: String,
        is_dir: bool,
    },
    Rename {
        from: String,
        to: String,
    },
    Download {
        remote: String,
        local: String,
        progress: Channel<TransferProgress>,
        /// Raised by `cancel_transfer` and polled between chunks; a copy
        /// that stops on it leaves no half-written file behind.
        cancel: CancelFlag,
    },
    DownloadDirectory {
        remote: String,
        local: String,
        progress: Channel<TransferProgress>,
        cancel: CancelFlag,
    },
    Upload {
        local: String,
        remote: String,
        progress: Channel<TransferProgress>,
        cancel: CancelFlag,
    },
    UploadDirectory {
        local: String,
        remote: String,
        progress: Channel<TransferProgress>,
        cancel: CancelFlag,
    },
}

#[derive(Debug)]
pub enum SftpResponse {
    Listing(DirListing),
    Properties(FileProperties),
    Path(String),
    Done,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgress {
    pub transferred: u64,
    pub total: u64,
}

pub enum SessionCommand {
    Write(Vec<u8>),
    /// Binary protocol data that needs transport-level backpressure. The
    /// owner resolves `reply` only after the bytes have actually been written
    /// to the PTY, SSH channel, or serial port.
    WriteConfirmed {
        data: Vec<u8>,
        reply: oneshot::Sender<Result<()>>,
    },
    Resize {
        cols: u16,
        rows: u16,
    },
    Sftp {
        request: SftpRequest,
        reply: oneshot::Sender<Result<SftpResponse>>,
    },
    /// The working directory of the shell's foreground job, for the Filer.
    /// Local sessions ask the OS, SSH sessions ask the server; see `cwd`.
    QueryCwd {
        reply: oneshot::Sender<Result<String>>,
    },
    Close,
}

pub struct SessionHandle {
    pub info: SessionInfo,
    pub tx: mpsc::UnboundedSender<SessionCommand>,
    /// What the session's bytes are in; keyboard text is encoded to it by
    /// `write_text` (see `encoding`).
    pub encoding: &'static Encoding,
    /// Serial sessions use a blocking owner thread. Joining it during close
    /// guarantees that the OS device handle is gone before the command returns.
    pub owner_thread: Option<std::thread::JoinHandle<()>>,
}

#[derive(Default)]
pub struct SessionManager {
    sessions: Mutex<HashMap<String, SessionHandle>>,
}

impl SessionManager {
    pub fn insert(&self, handle: SessionHandle) {
        self.sessions.lock().insert(handle.info.id.clone(), handle);
    }

    pub fn set_owner_thread(&self, id: &str, owner_thread: std::thread::JoinHandle<()>) {
        let mut guard = self.sessions.lock();
        if let Some(handle) = guard.get_mut(id) {
            handle.owner_thread = Some(owner_thread);
            return;
        }
        drop(guard);
        let _ = owner_thread.join();
    }

    pub fn remove(&self, id: &str) -> Option<SessionHandle> {
        self.sessions.lock().remove(id)
    }

    pub fn send(&self, id: &str, cmd: SessionCommand) -> Result<()> {
        let guard = self.sessions.lock();
        Self::dispatch(Self::handle(&guard, id)?, cmd)
    }

    /// Keyboard and paste text, encoded the way the session expects it.
    pub fn write_text(&self, id: &str, text: &str) -> Result<()> {
        let guard = self.sessions.lock();
        let handle = Self::handle(&guard, id)?;
        let bytes = encoding::encode_input(handle.encoding, text);
        Self::dispatch(handle, SessionCommand::Write(bytes))
    }

    fn handle<'a>(
        guard: &'a HashMap<String, SessionHandle>,
        id: &str,
    ) -> Result<&'a SessionHandle> {
        guard
            .get(id)
            .ok_or_else(|| AppError::new(format!("session {id} is not open")))
    }

    fn dispatch(handle: &SessionHandle, cmd: SessionCommand) -> Result<()> {
        handle
            .tx
            .send(cmd)
            .map_err(|_| AppError::new(format!("session {} has terminated", handle.info.id)))
    }

    /// Sends one bounded binary chunk and waits until the owning session has
    /// actually written it. Unlike the ordinary keyboard-input path, this
    /// applies backpressure so a large protocol transfer cannot accumulate in
    /// the unbounded command channel.
    pub async fn write_confirmed(&self, id: &str, data: Vec<u8>) -> Result<()> {
        let (reply, response) = oneshot::channel();
        self.send(id, SessionCommand::WriteConfirmed { data, reply })?;
        response
            .await
            .map_err(|_| AppError::new(format!("session {id} closed before writing binary data")))?
    }

    /// Round-trips an SFTP request through the owning session task.
    pub async fn sftp(&self, id: &str, request: SftpRequest) -> Result<SftpResponse> {
        let (reply, rx) = oneshot::channel();
        self.send(id, SessionCommand::Sftp { request, reply })?;
        rx.await
            .map_err(|_| AppError::new("session closed before the request completed"))?
    }

    /// Round-trips a working-directory query through the owning session.
    pub async fn query_cwd(&self, id: &str) -> Result<String> {
        let (reply, rx) = oneshot::channel();
        self.send(id, SessionCommand::QueryCwd { reply })?;
        rx.await
            .map_err(|_| AppError::new("session closed before the request completed"))?
    }
}

// --- events -----------------------------------------------------------------

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OutputEvent {
    id: String,
    /// base64 so that multi-byte UTF-8 sequences split across reads survive the
    /// trip intact; the frontend feeds the raw bytes straight into xterm.js.
    data: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct StateEvent {
    id: String,
    state: String,
    message: Option<String>,
}

pub fn emit_output(app: &AppHandle, id: &str, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let _ = app.emit(
        EVENT_OUTPUT,
        OutputEvent {
            id: id.to_string(),
            data: B64.encode(bytes),
        },
    );
}

/// Reports a change the session went through on its own: it came up, or the
/// peer / device / shell ended it. A close the frontend requested through
/// `close_session` is deliberately *not* reported: the frontend records that
/// state itself when the command returns, and it may reconnect under the
/// same session id right away, so a late "closed" from the old session would
/// otherwise be taken for the new one going down.
pub fn emit_state(app: &AppHandle, id: &str, state: &str, message: Option<String>) {
    let _ = app.emit(
        EVENT_STATE,
        StateEvent {
            id: id.to_string(),
            state: state.to_string(),
            message,
        },
    );
}

/// Coalesces small writes so a flood of output does not turn into a flood of
/// IPC messages. Callers must `flush` whenever their read loop goes idle.
/// Every byte pushed also goes to the session's recording, when the profile
/// asked for one (see `recording`); dropping the pump ends the recording.
pub struct OutputPump {
    app: AppHandle,
    id: String,
    buf: Vec<u8>,
    recorder: Option<Recorder>,
}

impl OutputPump {
    const MAX: usize = 64 * 1024;

    pub fn new(app: AppHandle, id: String, recorder: Option<Recorder>) -> Self {
        Self {
            app,
            id,
            buf: Vec::with_capacity(8192),
            recorder,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        if let Some(recorder) = &self.recorder {
            recorder.write(bytes);
        }
        self.buf.extend_from_slice(bytes);
        if self.buf.len() >= Self::MAX {
            self.flush();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn flush(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        emit_output(&self.app, &self.id, &self.buf);
        self.buf.clear();
    }
}

// --- helpers shared by the backends ----------------------------------------

/// Answers the request-reply commands a backend cannot serve, so the caller
/// gets an error instead of a dropped reply channel.
pub fn reject_unsupported(cmd: SessionCommand, kind: SessionKind) {
    match cmd {
        SessionCommand::Sftp { reply, .. } => {
            let _ = reply.send(Err(AppError::new(format!(
                "{:?} sessions have no remote filesystem",
                kind
            ))));
        }
        SessionCommand::QueryCwd { reply } => {
            let _ = reply.send(Err(AppError::new(format!(
                "{:?} sessions have no shell working directory",
                kind
            ))));
        }
        SessionCommand::WriteConfirmed { reply, .. } => {
            let _ = reply.send(Err(AppError::new(format!(
                "{:?} session does not accept binary terminal data",
                kind
            ))));
        }
        _ => {}
    }
}

/// Normalises a possibly-relative remote path into an absolute one.
pub fn join_remote(base: &str, name: &str) -> String {
    if name.starts_with('/') {
        return name.to_string();
    }
    if base.is_empty() || base == "/" {
        format!("/{name}")
    } else if base.ends_with('/') {
        format!("{base}{name}")
    } else {
        format!("{base}/{name}")
    }
}

/// Display name of a remote POSIX path, falling back to `"/"` for the root.
pub fn remote_entry_name(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.rsplit('/').next().unwrap_or(trimmed).to_string()
    }
}

pub fn sort_entries(entries: &mut [FileEntry]) {
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

pub fn make_info(id: &str, profile: &SessionProfile) -> SessionInfo {
    SessionInfo {
        id: id.to_string(),
        profile_id: if profile.id.is_empty() {
            None
        } else {
            Some(profile.id.clone())
        },
        name: profile.name.clone(),
        kind: profile.kind,
        protocol: profile.protocol().to_string(),
        address: profile.address(),
        color: profile.color.clone(),
        supports_remote_files: matches!(
            profile.kind,
            SessionKind::Ssh | SessionKind::Ftp | SessionKind::Sftp
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[tokio::test]
    async fn confirmed_binary_write_waits_for_the_session_owner() {
        let manager = Arc::new(SessionManager::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        manager.insert(SessionHandle {
            info: SessionInfo {
                id: "confirmed-write".into(),
                profile_id: None,
                name: "test".into(),
                kind: SessionKind::Ssh,
                protocol: "ssh".into(),
                address: "example.test:22".into(),
                color: None,
                supports_remote_files: true,
            },
            tx,
            encoding: encoding_rs::UTF_8,
            owner_thread: None,
        });

        let write_task = tokio::spawn({
            let manager = manager.clone();
            async move {
                manager
                    .write_confirmed("confirmed-write", vec![1, 2, 3, 4])
                    .await
            }
        });

        let command = rx.recv().await.expect("write command");
        let SessionCommand::WriteConfirmed { data, reply } = command else {
            panic!("expected a confirmed write command");
        };
        assert_eq!(data, vec![1, 2, 3, 4]);
        assert!(
            !write_task.is_finished(),
            "the caller must remain blocked until the owner finishes writing"
        );

        reply.send(Ok(())).expect("acknowledge write");
        write_task
            .await
            .expect("write task should not panic")
            .expect("confirmed write should succeed");
    }

    #[tokio::test]
    async fn text_is_encoded_for_the_session_it_goes_to() {
        let manager = SessionManager::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        manager.insert(SessionHandle {
            info: SessionInfo {
                id: "gbk".into(),
                profile_id: None,
                name: "test".into(),
                kind: SessionKind::Ssh,
                protocol: "ssh".into(),
                address: "example.test:22".into(),
                color: None,
                supports_remote_files: true,
            },
            tx,
            encoding: encoding_rs::GBK,
            owner_thread: None,
        });

        manager.write_text("gbk", "ls 你好\r").expect("write");
        let SessionCommand::Write(bytes) = rx.recv().await.expect("write command") else {
            panic!("expected a plain write");
        };
        assert_eq!(bytes, b"ls \xc4\xe3\xba\xc3\r".to_vec());

        assert!(manager.write_text("missing", "x").is_err());
    }
}
