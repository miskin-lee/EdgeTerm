//! The single UI-facing entry point into EdgeTerm's core.
//!
//! These operations are ordinary Rust methods on [`AppService`], and
//! background output travels over the pair of channels the UI passes to
//! [`AppService::new`]. Nothing in this module (or anything below it) knows
//! which UI toolkit drives it.

use async_channel::Receiver;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;
use tokio::sync::mpsc as tokio_mpsc;

use crate::error::{AppError, ErrorKind, Result, err};
use crate::fonts::FontFamily;
use crate::host::{ChannelHost, CoreEvent, EventProgress};
use crate::local_scope::{LocalScope, checked_absolute};
use crate::model::{
    APP_DATA_APP, APP_DATA_EXTENSION, APP_DATA_FORMAT, AppData, CommandHistoryEntry, DataSummary,
    DirListing, LocalCopySummary, OpenSessionOutcome, SavedCommand, SerialPortDesc, SessionGroup,
    SessionInfo, SessionKind, SessionProfile, Theme, ZmodemFileInfo,
};
use crate::session::auth::{AuthPrompter, AuthPrompts};
use crate::session::host_keys::HostKeyChanges;
use crate::session::recording::{self, Recorder};
use crate::session::ssh::{ConnectOutcome, SftpConnectOutcome, SshTransports};
use crate::session::transfer::Transfers;
use crate::session::{
    self, EventSink, ProgressSink, SessionCommand, SessionHandle, SessionManager, SftpRequest,
    SftpResponse, TransferProgress,
};
use crate::ssh_config::{self, SshConfigPreview, SshImportSummary};
use crate::store::{self, Store};
use crate::transfer_access::{TransferAccess, TransferKind};
use crate::transfer_io;

const MAX_APP_DATA_BYTES: u64 = 64 * 1024 * 1024;
const MAX_BACKGROUND_BYTES: u64 = 8 * 1024 * 1024;
/// How many UI events may wait before producers feel backpressure. Large
/// enough to absorb a burst of output, small enough to bound memory.
const EVENT_QUEUE_CAPACITY: usize = 2048;

/// Starts a helper process without waiting for it to exit. Opening a path or
/// URL used to call `.status()`, which blocked the UI thread until the
/// launcher (and on some systems the opened application) finished. A reaper
/// thread collects the child so it cannot linger as a zombie.
fn spawn_detached(command: &mut std::process::Command) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // The GUI binary has no console; without this flag `cmd /C start`
        // would open a console window that flashes while it launches.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(err)?;
    std::thread::Builder::new()
        .name("edgeterm-open".into())
        .spawn(move || {
            if let Err(error) = child.wait() {
                crate::log_error!("EdgeTerm: could not reap helper process: {error}");
            }
        })
        .map_err(err)?;
    Ok(())
}

/// Process-wide tokio runtime shared by SSH, SFTP, FTP, Telnet and the
/// blocking file operations that need `spawn_blocking`. GPUI has its own
/// foreground executor, but the network stack is built on tokio, so all
/// protocol work runs here and talks to the UI through [`CoreEvent`].
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("edgeterm-core")
            .build()
            .expect("create EdgeTerm tokio runtime")
    })
}

/// Shared core state plus the UI event channel.
pub struct AppService {
    pub sessions: SessionManager,
    pub store: Store,
    pub auth_prompts: AuthPrompts,
    pub host_key_changes: HostKeyChanges,
    pub transfers: Transfers,
    pub ssh_transports: SshTransports,
    pub transfer_access: TransferAccess,
    pub local_scope: LocalScope,
    host: ChannelHost,
}

impl AppService {
    /// Builds the service. Returns the matching event receiver the UI drains.
    pub fn new() -> (Arc<Self>, Receiver<CoreEvent>) {
        let (tx, rx) = async_channel::bounded(EVENT_QUEUE_CAPACITY);
        let service = Arc::new(Self {
            sessions: Default::default(),
            store: Store::load(),
            auth_prompts: Default::default(),
            host_key_changes: Default::default(),
            transfers: Default::default(),
            ssh_transports: Default::default(),
            transfer_access: Default::default(),
            local_scope: Default::default(),
            host: ChannelHost::new(tx),
        });
        (service, rx)
    }

    pub fn event_sink(&self) -> Arc<dyn EventSink> {
        Arc::new(self.host.clone())
    }

    fn progress(&self, transfer: Option<String>) -> Arc<dyn ProgressSink> {
        Arc::new(EventProgress::new(self.host.clone(), transfer))
    }

    // --- profiles and groups -------------------------------------------------

    pub fn list_profiles(&self) -> Vec<SessionProfile> {
        self.store.list()
    }

    pub fn recovery_warnings(&self) -> Vec<String> {
        self.store.recovery_warnings()
    }

    pub fn save_profile(&self, profile: SessionProfile) -> Result<SessionProfile> {
        self.store.save(profile)
    }

    pub fn duplicate_profile(&self, id: &str) -> Result<SessionProfile> {
        self.store.duplicate(id)
    }

    pub fn delete_profile(&self, id: &str) -> Result<()> {
        self.store.delete(id)
    }

    pub fn list_session_groups(&self) -> Vec<SessionGroup> {
        self.store.list_groups()
    }

    pub fn save_session_group(&self, group: SessionGroup) -> Result<SessionGroup> {
        self.store.save_group(group)
    }

    pub fn delete_session_group(&self, id: &str) -> Result<()> {
        self.store.delete_group(id)
    }

    // --- sender commands / history ------------------------------------------

    pub fn list_sender_commands(&self) -> Vec<SavedCommand> {
        self.store.list_sender_commands()
    }

    pub fn save_sender_command(&self, command: SavedCommand) -> Result<SavedCommand> {
        self.store.save_sender_command(command)
    }

    pub fn delete_sender_command(&self, id: &str) -> Result<()> {
        self.store.delete_sender_command(id)
    }

    pub fn list_command_history(&self) -> Vec<CommandHistoryEntry> {
        self.store.list_command_history()
    }

    pub fn record_command(&self, command: &str, host: &str) -> Result<()> {
        self.store.record_command(command, host)
    }

    pub fn delete_command_history(&self, command: &str) -> Result<()> {
        self.store.delete_command_history(command)
    }

    pub fn clear_command_history(&self) -> Result<()> {
        self.store.clear_command_history()
    }

    // --- settings / data export / import -------------------------------------

    pub fn export_session_data(&self, path: &str, exported_at: &str) -> Result<DataSummary> {
        require_data_file_path(path)?;
        let mut data = self.store.snapshot();
        data.exported_at = Some(exported_at.to_string());
        data.settings = None;
        let summary = DataSummary {
            profiles: data.profiles.len(),
            groups: data.groups.len(),
            sender_commands: data.sender_commands.len(),
            skipped_sender_commands: 0,
        };
        write_data_file(path, &data)?;
        Ok(summary)
    }

    pub fn export_settings_data(
        &self,
        path: &str,
        settings: Value,
        exported_at: &str,
    ) -> Result<()> {
        require_data_file_path(path)?;
        let data = AppData {
            app: APP_DATA_APP.to_string(),
            format: APP_DATA_FORMAT,
            exported_at: Some(exported_at.to_string()),
            settings: Some(settings),
            profiles: Vec::new(),
            groups: Vec::new(),
            sender_commands: Vec::new(),
        };
        write_data_file(path, &data)
    }

    pub fn read_app_data(&self, path: &str) -> Result<AppData> {
        require_data_file_path(path)?;
        let raw = read_bounded_json(Path::new(path))?;
        let mut data: AppData = serde_json::from_str(&raw)
            .map_err(|error| AppError::new(format!("not an EdgeTerm data file: {error}")))?;
        store::validate_app_data(&data)?;
        data.profiles = data
            .profiles
            .into_iter()
            .map(store::redact_profile)
            .collect();
        Ok(data)
    }

    pub fn import_app_data(&self, data: AppData) -> Result<DataSummary> {
        if data.profiles.is_empty() && data.groups.is_empty() && data.sender_commands.is_empty() {
            return Err(AppError::new(
                "the file contains no sessions: use Import Settings for a settings file",
            ));
        }
        self.store.import_data(data)
    }

    // --- OpenSSH config import ----------------------------------------------

    pub fn default_ssh_config_path(&self) -> String {
        ssh_config::Context::from_environment()
            .default_config_path()
            .to_string_lossy()
            .into_owned()
    }

    pub fn read_ssh_config(&self, path: &str) -> Result<SshConfigPreview> {
        let context = ssh_config::Context::from_environment();
        ssh_config::preview(&self.store, Path::new(path), &context)
    }

    pub fn import_ssh_config(
        &self,
        path: &str,
        aliases: Vec<String>,
        group_id: Option<String>,
    ) -> Result<SshImportSummary> {
        let context = ssh_config::Context::from_environment();
        let entries = ssh_config::parse_file(Path::new(path), &context)?;
        ssh_config::import(&self.store, &entries, &aliases, group_id, &context)
    }

    // --- sessions ------------------------------------------------------------

    /// Opens a session under a caller-minted id. See the original
    /// `open_session` command for the host-key and transport-reuse contract.
    pub async fn open_session(
        &self,
        profile: SessionProfile,
        session_id: String,
        reuse_session_id: Option<String>,
        cols: u16,
        rows: u16,
    ) -> Result<OpenSessionOutcome> {
        let name = profile.name.clone();
        let outcome = self
            .start_session(profile, session_id, reuse_session_id, cols, rows)
            .await;
        if let Err(error) = &outcome
            && error.kind() != ErrorKind::Cancelled
        {
            crate::log_error!("session {name} could not be opened: {error}");
        }
        outcome
    }

    async fn start_session(
        &self,
        profile: SessionProfile,
        session_id: String,
        reuse_session_id: Option<String>,
        cols: u16,
        rows: u16,
    ) -> Result<OpenSessionOutcome> {
        let id = if session_id.is_empty() {
            uuid::Uuid::new_v4().to_string()
        } else {
            session_id
        };
        let connecting = self.ssh_transports.begin_connect(&id);
        if connecting.cancellation().is_cancelled() {
            return Err(AppError::cancelled(format!(
                "connection for {id} was closed"
            )));
        }
        let profile = if !profile.id.is_empty() {
            match self.store.get(&profile.id)? {
                Some(saved) => merge_secrets(saved, profile),
                None => profile,
            }
        } else {
            profile
        };
        let (tx, rx) = tokio_mpsc::channel(session::COMMAND_QUEUE);
        let events = self.event_sink();
        let info = session::make_info(&id, &profile);
        let start_recording = || -> Result<Option<Recorder>> {
            if !profile.record {
                return Ok(None);
            }
            Recorder::start(&id, &profile).map(Some)
        };
        let close_cancel = Arc::new(session::CancelFlag::default());
        let mut close_socket = None;
        let owner_thread = match profile.kind {
            SessionKind::Ftp => {
                let connect_profile = profile.clone();
                let conn =
                    tokio::task::spawn_blocking(move || session::ftp::connect(&connect_profile))
                        .await
                        .map_err(|e| AppError::new(format!("ftp connection task failed: {e}")))??;
                let (thread, socket) = session::ftp::spawn(
                    events.clone(),
                    id.clone(),
                    conn,
                    rx,
                    close_cancel.clone(),
                )?;
                close_socket = socket;
                Some(thread)
            }
            SessionKind::Local => {
                let recorder = start_recording()?;
                session::local::spawn(
                    events.clone(),
                    id.clone(),
                    &profile,
                    rx,
                    recorder,
                    cols,
                    rows,
                )?;
                None
            }
            SessionKind::Serial => {
                let recorder = start_recording()?;
                Some(session::serial::spawn(
                    events.clone(),
                    id.clone(),
                    &profile,
                    rx,
                    recorder,
                )?)
            }
            SessionKind::Telnet => {
                let stream = session::telnet::connect(&profile).await?;
                let recorder = start_recording()?;
                session::telnet::spawn(
                    events.clone(),
                    id.clone(),
                    stream,
                    profile.port.unwrap_or(session::telnet::DEFAULT_PORT),
                    rx,
                    recorder,
                    session::telnet::AutoLogin::new(&profile, Instant::now()),
                );
                None
            }
            SessionKind::Ssh => {
                let shared = match reuse_session_id
                    .as_deref()
                    .and_then(|reuse| self.ssh_transports.get(reuse))
                {
                    Some(transport) => Some(
                        session::ssh::connect_on(
                            transport,
                            &profile,
                            &connecting.cancellation(),
                            cols,
                            rows,
                        )
                        .await?,
                    ),
                    None => None,
                };
                let conn = match shared {
                    Some(conn) => conn,
                    None => {
                        let prompter = AuthPrompter::ui(events.as_ref(), &self.auth_prompts, &id);
                        match session::ssh::connect(
                            &profile,
                            &self.store.jump_chain(&profile)?,
                            &prompter,
                            &connecting.cancellation(),
                            cols,
                            rows,
                        )
                        .await?
                        {
                            ConnectOutcome::Ready(conn) => conn,
                            ConnectOutcome::HostKeyChanged(change) => {
                                return Ok(OpenSessionOutcome::HostKeyChanged {
                                    change: self.host_key_changes.register(change),
                                });
                            }
                        }
                    }
                };
                self.ssh_transports.register(&id, &conn.transport());
                let recorder = start_recording()?;
                session::ssh::spawn(events.clone(), id.clone(), conn, rx, recorder);
                None
            }
            SessionKind::Sftp => {
                let shared = match reuse_session_id
                    .as_deref()
                    .and_then(|reuse| self.ssh_transports.get(reuse))
                {
                    Some(transport) => Some(session::ssh::connect_sftp_on(transport, &profile)?),
                    None => None,
                };
                let conn = match shared {
                    Some(conn) => conn,
                    None => {
                        let prompter = AuthPrompter::ui(events.as_ref(), &self.auth_prompts, &id);
                        match session::ssh::connect_sftp(
                            &profile,
                            &self.store.jump_chain(&profile)?,
                            &prompter,
                            &connecting.cancellation(),
                        )
                        .await?
                        {
                            SftpConnectOutcome::Ready(conn) => conn,
                            SftpConnectOutcome::HostKeyChanged(change) => {
                                return Ok(OpenSessionOutcome::HostKeyChanged {
                                    change: self.host_key_changes.register(change),
                                });
                            }
                        }
                    }
                };
                self.ssh_transports.register(&id, &conn.transport());
                session::ssh::spawn_sftp(events.clone(), id.clone(), conn, rx);
                None
            }
        };
        self.sessions.insert(SessionHandle {
            info: info.clone(),
            tx,
            encoding: session::encoding::terminal_encoding(&profile),
            owner_thread,
            close_cancel,
            close_socket,
        });
        Ok(OpenSessionOutcome::Connected { info })
    }

    pub fn accept_host_key(&self, id: &str) -> Result<()> {
        let change = self.host_key_changes.peek(id).ok_or_else(|| {
            AppError::new("this host key change is no longer waiting for a decision")
        })?;
        session::ssh::accept_host_key(&change.host, change.port, &change.public_key)?;
        self.host_key_changes.forget(id);
        Ok(())
    }

    pub fn answer_auth_prompt(&self, id: &str, responses: Option<Vec<String>>) -> Result<()> {
        self.auth_prompts.answer(id, responses)
    }

    pub fn close_session(&self, id: &str, cancel_pending: bool) -> Result<()> {
        self.ssh_transports.cancel_connect(id, cancel_pending);
        self.ssh_transports.forget(id);
        if let Some(handle) = self.sessions.remove(id) {
            handle.close_cancel.cancel();
            if let Some(socket) = &handle.close_socket {
                let _ = socket.shutdown(std::net::Shutdown::Both);
            }
            let _ = handle.tx.try_send(SessionCommand::Close);
            drop(handle.tx);
            if let Some(owner_thread) = handle.owner_thread
                && handle.info.kind == SessionKind::Serial
            {
                owner_thread.join().map_err(|_| {
                    AppError::new(format!("serial session {id} panicked while closing"))
                })?;
            }
        }
        Ok(())
    }

    pub fn list_sessions(&self) -> Vec<SessionInfo> {
        self.sessions.list()
    }

    pub fn write_session(&self, id: &str, text: &str) -> Result<()> {
        self.sessions.write_text(id, text)
    }

    pub async fn write_session_bytes(&self, id: &str, bytes: Vec<u8>) -> Result<()> {
        self.sessions.write_confirmed(id, bytes).await
    }

    pub fn resize_session(&self, id: &str, cols: u16, rows: u16) -> Result<()> {
        self.sessions
            .send(id, SessionCommand::Resize { cols, rows })
    }

    pub async fn session_cwd(&self, id: &str) -> Result<String> {
        self.sessions.query_cwd(id).await
    }

    /// Runs a read-only POSIX `sh` script on the SSH transport of `id`.
    /// The resource monitor uses it to sample the host the active session is
    /// connected to; shell and SFTP sessions both keep a transport here.
    pub async fn session_exec(&self, id: &str, script: &str) -> Result<String> {
        let transport = self
            .ssh_transports
            .get(id)
            .ok_or_else(|| AppError::new(format!("session {id} has no SSH connection")))?;
        session::ssh::exec_capture(&transport, script, std::time::Duration::from_secs(5)).await
    }

    pub fn default_recording_dir(&self) -> String {
        recording::default_dir().display().to_string()
    }

    pub fn list_serial_ports(&self) -> Result<Vec<SerialPortDesc>> {
        session::serial::list_ports()
    }

    // --- local filesystem ----------------------------------------------------

    pub fn local_home(&self) -> String {
        crate::fs_local::home()
    }

    pub fn local_hostname(&self) -> String {
        session::cwd::local_hostname()
    }

    pub fn local_list(&self, path: &str) -> Result<DirListing> {
        let listing = crate::fs_local::list(path)?;
        self.local_scope.grant(Path::new(&listing.path));
        Ok(listing)
    }

    pub fn local_parent(&self, path: &str) -> String {
        crate::fs_local::parent_of(path)
    }

    pub fn local_mkdir(&self, path: &str) -> Result<()> {
        self.local_scope.require_entry(path)?;
        crate::fs_local::mkdir(path)
    }

    pub fn local_create_file(&self, path: &str) -> Result<()> {
        self.local_scope.require_entry(path)?;
        crate::fs_local::create_file(path)
    }

    pub fn local_is_directory(&self, path: &str) -> bool {
        crate::fs_local::is_directory(path)
    }

    pub fn open_local_path(&self, path: &str) -> Result<()> {
        let mut command = if cfg!(target_os = "macos") {
            let mut command = std::process::Command::new("open");
            command.arg(path);
            command
        } else if cfg!(windows) {
            let mut command = std::process::Command::new("cmd");
            command.args(["/C", "start", "", path]);
            command
        } else {
            let mut command = std::process::Command::new("xdg-open");
            command.arg(path);
            command
        };
        spawn_detached(&mut command)
    }

    /// Opens the system "Open with…" chooser for a local file.
    pub fn open_with_dialog(&self, path: &str) -> Result<()> {
        if cfg!(windows) {
            let mut command = std::process::Command::new("rundll32.exe");
            command.args(["shell32.dll,OpenAs_RunDLL", path]);
            return spawn_detached(&mut command);
        }
        let mut command = if cfg!(target_os = "macos") {
            let mut command = std::process::Command::new("open");
            command.args(["-R", path]);
            command
        } else {
            let mut command = std::process::Command::new("xdg-open");
            command.arg(path);
            command
        };
        spawn_detached(&mut command)
    }

    /// Opens a URL with the system's default handler.
    pub fn open_url(&self, url: &str) -> Result<()> {
        let mut command = if cfg!(target_os = "macos") {
            let mut command = std::process::Command::new("open");
            command.arg(url);
            command
        } else if cfg!(windows) {
            let mut command = std::process::Command::new("cmd");
            command.args(["/C", "start", "", url]);
            command
        } else {
            let mut command = std::process::Command::new("xdg-open");
            command.arg(url);
            command
        };
        spawn_detached(&mut command)
    }

    /// Opens a local file with a specific application name or path.
    pub fn open_local_with_app(&self, path: &str, app: &str) -> Result<()> {
        let mut command = if cfg!(target_os = "macos") {
            let mut command = std::process::Command::new("open");
            command.args(["-a", app, path]);
            command
        } else if cfg!(windows) {
            let mut command = std::process::Command::new("cmd");
            command.args(["/C", "start", "", app, path]);
            command
        } else {
            let mut command = std::process::Command::new(app);
            command.arg(path);
            command
        };
        spawn_detached(&mut command)
    }

    pub fn local_rename(&self, from: &str, to: &str) -> Result<()> {
        self.local_scope.require_entry(from)?;
        self.local_scope.require_entry(to)?;
        crate::fs_local::rename(from, to)
    }

    pub fn local_remove(
        &self,
        path: &str,
        is_dir: bool,
        recursive: bool,
        transfer: Option<String>,
    ) -> Result<()> {
        self.local_scope.require_entry(path)?;
        let active = self.transfers.begin(transfer.clone());
        let cancel = active.flag();
        let progress = self.progress(transfer);
        crate::fs_local::remove(path, is_dir, recursive, progress.as_ref(), &cancel)
    }

    pub fn local_copy_into(
        &self,
        source: &str,
        destination: &str,
        transfer: Option<String>,
    ) -> Result<LocalCopySummary> {
        self.local_scope.require_dir(destination)?;
        let active = self.transfers.begin(transfer.clone());
        let cancel = active.flag();
        let progress = self.progress(transfer);
        crate::fs_local::copy_into(source, destination, progress.as_ref(), &cancel)
    }

    // --- remote filesystem (SFTP/FTP) ---------------------------------------

    pub async fn sftp_home(&self, id: &str) -> Result<String> {
        expect_path(self.sessions.sftp(id, SftpRequest::Home).await?)
    }

    pub async fn sftp_list(&self, id: &str, path: String) -> Result<DirListing> {
        expect_listing(self.sessions.sftp(id, SftpRequest::List { path }).await?)
    }

    pub async fn sftp_canonicalize(&self, id: &str, path: String) -> Result<String> {
        expect_path(
            self.sessions
                .sftp(id, SftpRequest::Canonicalize { path })
                .await?,
        )
    }

    pub async fn sftp_mkdir(&self, id: &str, path: String) -> Result<()> {
        self.sessions.sftp(id, SftpRequest::Mkdir { path }).await?;
        Ok(())
    }

    pub async fn sftp_create_file(&self, id: &str, path: String) -> Result<()> {
        self.sessions
            .sftp(id, SftpRequest::CreateFile { path })
            .await?;
        Ok(())
    }

    pub async fn sftp_rename(&self, id: &str, from: String, to: String) -> Result<()> {
        self.sessions
            .sftp(id, SftpRequest::Rename { from, to })
            .await?;
        Ok(())
    }

    pub async fn sftp_remove(
        &self,
        id: &str,
        path: String,
        is_dir: bool,
        recursive: bool,
        transfer: Option<String>,
    ) -> Result<()> {
        let active = self.transfers.begin(transfer.clone());
        self.sessions
            .sftp(
                id,
                SftpRequest::Remove {
                    path,
                    is_dir,
                    recursive,
                    progress: self.progress(transfer),
                    cancel: active.flag(),
                },
            )
            .await?;
        Ok(())
    }

    pub async fn sftp_download(
        &self,
        id: &str,
        remote: String,
        local: String,
        transfer: Option<String>,
    ) -> Result<()> {
        checked_absolute(&local)?;
        if !self.local_scope.allows_transfer(&local, true) {
            self.transfer_access
                .require_transfer(&local, TransferKind::Write)?;
        }
        let active = self.transfers.begin(transfer.clone());
        self.sessions
            .sftp(
                id,
                SftpRequest::Download {
                    remote,
                    local,
                    progress: self.progress(transfer),
                    cancel: active.flag(),
                },
            )
            .await?;
        Ok(())
    }

    pub async fn sftp_upload(
        &self,
        id: &str,
        local: String,
        remote: String,
        transfer: Option<String>,
    ) -> Result<()> {
        checked_absolute(&local)?;
        if !self.local_scope.allows_transfer(&local, false) {
            self.transfer_access
                .require_transfer(&local, TransferKind::Read)?;
        }
        let active = self.transfers.begin(transfer.clone());
        self.sessions
            .sftp(
                id,
                SftpRequest::Upload {
                    local,
                    remote,
                    progress: self.progress(transfer),
                    cancel: active.flag(),
                },
            )
            .await?;
        Ok(())
    }

    /// Copies a whole remote directory tree into `local`.
    pub async fn sftp_download_directory(
        &self,
        id: &str,
        remote: String,
        local: String,
        transfer: Option<String>,
    ) -> Result<()> {
        checked_absolute(&local)?;
        if !self.local_scope.allows_transfer(&local, true) {
            self.transfer_access
                .require_transfer(&local, TransferKind::Write)?;
        }
        let active = self.transfers.begin(transfer.clone());
        self.sessions
            .sftp(
                id,
                SftpRequest::DownloadDirectory {
                    remote,
                    local,
                    progress: self.progress(transfer),
                    cancel: active.flag(),
                },
            )
            .await?;
        Ok(())
    }

    /// Copies a whole local directory tree into `remote`.
    pub async fn sftp_upload_directory(
        &self,
        id: &str,
        local: String,
        remote: String,
        transfer: Option<String>,
    ) -> Result<()> {
        checked_absolute(&local)?;
        if !self.local_scope.allows_transfer(&local, false) {
            self.transfer_access
                .require_transfer(&local, TransferKind::Read)?;
        }
        let active = self.transfers.begin(transfer.clone());
        self.sessions
            .sftp(
                id,
                SftpRequest::UploadDirectory {
                    local,
                    remote,
                    progress: self.progress(transfer),
                    cancel: active.flag(),
                },
            )
            .await?;
        Ok(())
    }

    pub fn cancel_transfer(&self, transfer: &str) {
        self.transfers.cancel(transfer);
    }

    // --- ZMODEM / XMODEM local bridge ---------------------------------------

    pub fn grant_transfer_path(&self, path: &str, kind: TransferKind) {
        self.transfer_access.grant(PathBuf::from(path), kind);
    }

    pub async fn zmodem_file_info(&self, path: &str) -> Result<ZmodemFileInfo> {
        transfer_io::file_info(&self.transfer_access, path).await
    }

    pub async fn zmodem_read_chunk(&self, path: &str, offset: u64, length: u32) -> Result<String> {
        transfer_io::read_chunk(&self.transfer_access, path, offset, length).await
    }

    pub async fn zmodem_create_file(&self, path: &str) -> Result<()> {
        transfer_io::create_file(&self.transfer_access, path).await
    }

    pub async fn zmodem_write_chunk(&self, path: &str, offset: u64, data: &str) -> Result<()> {
        transfer_io::write_chunk(&self.transfer_access, path, offset, data).await
    }

    pub async fn zmodem_finish_file(&self, path: &str, size: u64) -> Result<()> {
        transfer_io::finish_file(&self.transfer_access, path, size).await
    }

    // --- fonts ---------------------------------------------------------------

    pub fn list_system_fonts(&self) -> Vec<FontFamily> {
        crate::fonts::system_font_families()
    }

    pub fn system_monospace_family(&self) -> Option<String> {
        crate::fonts::system_monospace_family()
    }

    // --- appearance / startup preferences ------------------------------------

    pub fn save_startup_theme(&self, theme: Theme) -> Result<()> {
        store::save_startup_theme(theme)
    }

    pub fn save_startup_compatibility_mode(&self, enabled: bool) -> Result<()> {
        store::save_startup_compatibility_mode(enabled)
    }

    pub fn startup_window(&self) -> Option<store::WindowGeometry> {
        store::startup_window()
    }

    pub fn save_window_geometry(&self, geometry: store::WindowGeometry) -> Result<()> {
        store::save_window_geometry(geometry)
    }

    pub fn save_background_image(&self, path: &str, keep: Option<&str>) -> Result<String> {
        let source = Path::new(path);
        let ext = match source
            .extension()
            .and_then(|x| x.to_str())
            .map(|x| x.to_ascii_lowercase())
            .as_deref()
        {
            Some("png") => "png",
            Some("jpg") | Some("jpeg") => "jpg",
            Some("webp") => "webp",
            Some("gif") => "gif",
            Some("bmp") => "bmp",
            _ => return Err(AppError::new("unsupported image format")),
        };
        let metadata = std::fs::metadata(source)
            .map_err(|err| AppError::new(format!("cannot read image: {err}")))?;
        if !metadata.is_file() {
            return Err(AppError::new("not a file"));
        }
        if metadata.len() > MAX_BACKGROUND_BYTES {
            return Err(AppError::new("image is larger than 8 MB"));
        }
        let dir = background_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|err| AppError::new(format!("cannot create image directory: {err}")))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let name = format!("background-{stamp}.{ext}");
        std::fs::copy(source, dir.join(&name))
            .map_err(|err| AppError::new(format!("cannot copy image: {err}")))?;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let other = entry.file_name();
                let other = other.to_string_lossy();
                if other.starts_with("background-")
                    && other != name
                    && Some(other.as_ref()) != keep
                    && let Err(error) = std::fs::remove_file(entry.path())
                {
                    crate::log_error!(
                        "EdgeTerm: could not remove old background image {}: {error}",
                        entry.path().display()
                    );
                }
            }
        }
        Ok(name)
    }

    /// Filesystem path of a saved background image, for renderers that load
    /// the file directly.
    pub fn background_image_path(&self, name: &str) -> Result<String> {
        Ok(checked_background_path(name)?
            .to_string_lossy()
            .into_owned())
    }

    pub fn read_background_image(&self, name: &str) -> Result<Vec<u8>> {
        let path = checked_background_path(name)?;
        let bytes = std::fs::read(&path)
            .map_err(|err| AppError::new(format!("cannot read image: {err}")))?;
        if bytes.len() as u64 > MAX_BACKGROUND_BYTES {
            return Err(AppError::new("image is larger than 8 MB"));
        }
        Ok(bytes)
    }

    pub fn delete_background_image(&self, name: &str) -> Result<()> {
        match std::fs::remove_file(checked_background_path(name)?) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(AppError::new(format!("cannot remove image: {err}"))),
        }
    }
}

fn background_dir() -> PathBuf {
    store::config_dir().join("backgrounds")
}

fn checked_background_path(name: &str) -> Result<PathBuf> {
    let path = Path::new(name);
    if !name.starts_with("background-")
        || path.file_name().and_then(|part| part.to_str()) != Some(name)
    {
        return Err(AppError::new("invalid background image name"));
    }
    Ok(background_dir().join(name))
}

fn merge_secrets(mut saved: SessionProfile, incoming: SessionProfile) -> SessionProfile {
    if incoming.password.is_some() {
        saved.password = incoming.password;
    }
    if incoming.passphrase.is_some() {
        saved.passphrase = incoming.passphrase;
    }
    saved
}

fn expect_listing(response: SftpResponse) -> Result<DirListing> {
    match response {
        SftpResponse::Listing(listing) => Ok(listing),
        _ => Err(AppError::new("unexpected sftp response")),
    }
}

fn expect_path(response: SftpResponse) -> Result<String> {
    match response {
        SftpResponse::Path(path) => Ok(path),
        _ => Err(AppError::new("unexpected sftp response")),
    }
}

fn require_data_file_path(path: &str) -> Result<()> {
    let path = checked_absolute(path)
        .map_err(|error| AppError::new(format!("not an EdgeTerm data file: {error}")))?;
    if store::is_data_file_path(&path) {
        Ok(())
    } else {
        Err(AppError::new(format!(
            "not an EdgeTerm data file: expected a .{APP_DATA_EXTENSION} file"
        )))
    }
}

fn read_bounded_json(path: &Path) -> Result<String> {
    let file = std::fs::File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(AppError::new("not a regular EdgeTerm data file"));
    }
    if metadata.len() > MAX_APP_DATA_BYTES {
        return Err(AppError::new(format!(
            "EdgeTerm data file is larger than {} MiB",
            MAX_APP_DATA_BYTES / 1024 / 1024
        )));
    }
    let mut bytes = Vec::new();
    file.take(MAX_APP_DATA_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_APP_DATA_BYTES {
        return Err(AppError::new("EdgeTerm data file is too large"));
    }
    String::from_utf8(bytes)
        .map_err(|_| AppError::new("not an EdgeTerm data file: expected UTF-8 JSON"))
}

fn write_data_file(path: &str, data: &AppData) -> Result<()> {
    let payload = serde_json::to_string_pretty(data)?;
    store::write_owner_only(Path::new(path), &payload)
}

/// Progress callback used by helpers that do not need a named transfer.
pub fn progress_callback(
    f: impl Fn(TransferProgress) + Send + Sync + 'static,
) -> Arc<dyn ProgressSink> {
    Arc::new(crate::host::CallbackProgress(f))
}

/// Convenience for blocking work queued on the shared runtime.
pub fn block_on<F: std::future::Future>(future: F) -> F::Output {
    runtime().block_on(future)
}
