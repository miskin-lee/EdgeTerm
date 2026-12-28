use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionKind {
    Local,
    Ssh,
    Ftp,
    Sftp,
    Serial,
    Telnet,
}

/// The colour theme of the user interface. It is a front-end setting kept in
/// the webview's own storage; the backend only remembers the last one so the
/// next window can be created in its background colour (`store::startup_theme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    Dark,
    Light,
    /// The two palettes ported from serialX; see `ThemeMode` in `src/types.ts`.
    SerialxDark,
    SerialxLight,
}

impl Default for Theme {
    /// The palette the stylesheet starts from.
    fn default() -> Self {
        Theme::Dark
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub enum AuthKind {
    #[default]
    Password,
    PublicKey,
    Agent,
}

/// A saved connection. One profile can be opened many times; each open produces
/// a separate live session with its own id.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionProfile {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub kind: SessionKind,
    /// Tab / tree dot colour, as a CSS colour string.
    #[serde(default)]
    pub color: Option<String>,
    /// Session panel group holding this profile; `None` lists it directly
    /// under its kind's top-level heading.
    #[serde(default)]
    pub group_id: Option<String>,

    // --- terminal text (local / ssh / telnet / serial) ---
    /// Character encoding of the terminal byte stream, as a WHATWG label
    /// (`gbk`, `big5`, `shift_jis`, …); absent or unknown means UTF-8.
    /// Output is decoded in the frontend right before it reaches xterm —
    /// after the ZMODEM / XMODEM sentries, which need the raw bytes — and
    /// keyboard input is encoded by `SessionManager::write_text`; the
    /// binary write path never converts. See `session::encoding`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    /// Locale handed to the shell as `LANG`: put in a local shell's
    /// environment, requested from an SSH server (which applies it only with
    /// `AcceptEnv LANG`). Absent means automatic; see `session::locale`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// What the Backspace key sends: `controlH` for `^H` (0x08), which old
    /// network gear, serial consoles and some Unix systems take as erase;
    /// absent means `^?` (0x7f), xterm's own. The key is translated in the
    /// frontend (`TerminalController.filterKey`); nothing here reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backspace: Option<String>,
    /// Whether every session opened from this profile writes the terminal
    /// output it receives to a file, one file per connection. Off unless the
    /// dialog's checkbox was ticked; see `session::recording`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub record: bool,
    /// Folder the recordings are written to; absent means
    /// `session::recording::default_dir`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_dir: Option<String>,
    /// Whether closing a session opened from this profile asks for
    /// confirmation first. Absent means it does — the ask predates the
    /// per-profile switch; only an explicit false turns it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_close: Option<bool>,

    // --- local ---
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,

    // --- ssh / ftp / telnet (host and port only) ---
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub auth: Option<AuthKind>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub private_key_path: Option<String>,
    #[serde(default)]
    pub passphrase: Option<String>,
    /// Saved SSH / SFTP profile to tunnel through (OpenSSH's `ProxyJump`):
    /// the transport to that host is opened first and this session's SSH
    /// handshake runs inside a `direct-tcpip` channel on it, so a host only
    /// reachable from the jump host's network can be opened directly. The
    /// jump profile may itself name a jump host, giving a chain; see
    /// `Store::jump_chain`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_profile_id: Option<String>,
    /// Whether the SSH handshake may fall back to what old firmware speaks:
    /// the legacy algorithm set (SHA-1 key exchanges, CBC ciphers and SHA-1
    /// MACs, plus the SHA-1 `ssh-rsa` host key signature, each offered after
    /// every modern choice) and host keys whose integers the server padded
    /// with redundant leading zero bytes in violation of RFC 4251. One switch
    /// because the devices that need one need the other. Off unless the
    /// dialog's checkbox was ticked; see `session::ssh`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy_compat: bool,
    /// Whether an SSH shell session offers the server's files over SFTP in
    /// the Filer. Absent or `true` means yes; `false` leaves the Filer on the
    /// local disk, for servers whose SFTP subsystem hangs or is unwelcome.
    /// The dialog turns this off when legacy compatibility is ticked, and a
    /// profile saved before this existed keeps the old behaviour (on) unless
    /// it carries `legacy_compat`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_sftp: Option<bool>,
    /// Where a profile saved before the two opt-ins were merged still carries
    /// the legacy algorithm choice. Read-only: `fold_legacy_compat` moves it
    /// into `legacy_compat` when the profile is loaded.
    #[serde(default, rename = "legacyAlgorithms", skip_serializing)]
    pub legacy_algorithms: bool,
    /// The other half of the merged opt-in, kept for reading the same old
    /// profiles; see `legacy_algorithms`.
    #[serde(default, rename = "lenientKeyEncoding", skip_serializing)]
    pub lenient_key_encoding: bool,

    // --- serial ---
    #[serde(default)]
    pub port_name: Option<String>,
    #[serde(default)]
    pub baud_rate: Option<u32>,
    #[serde(default)]
    pub data_bits: Option<u8>,
    #[serde(default)]
    pub stop_bits: Option<u8>,
    /// `none` | `odd` | `even`
    #[serde(default)]
    pub parity: Option<String>,
    /// `none` | `software` | `hardware`
    #[serde(default)]
    pub flow_control: Option<String>,
}

/// Longest jump-host chain a session may be tunnelled through. Deeper chains
/// are almost certainly a configuration mistake and each hop costs a full
/// handshake, so the store refuses them rather than following them.
pub const MAX_JUMP_HOPS: usize = 8;

impl SessionProfile {
    /// Whether the profile rides an SSH transport, and can therefore be a jump
    /// host or use one.
    pub fn is_ssh_transport(&self) -> bool {
        matches!(self.kind, SessionKind::Ssh | SessionKind::Sftp)
    }

    /// Folds the two opt-ins a profile used to carry separately into the one
    /// `legacy_compat` switch. Enabled when either was: the devices that need
    /// one need the other, and a profile that had only one ticked was almost
    /// certainly about to have the other ticked too. Only an SSH transport
    /// keeps it, matching the dialog.
    pub fn fold_legacy_compat(&mut self) {
        if self.legacy_algorithms || self.lenient_key_encoding {
            self.legacy_compat = true;
        }
        self.legacy_algorithms = false;
        self.lenient_key_encoding = false;
        if !self.is_ssh_transport() {
            self.legacy_compat = false;
        }
        // Auto-SFTP arrived after legacy compatibility, so a profile carrying
        // the old opt-in has no answer of its own. Old devices are exactly the
        // ones whose SFTP subsystem may hang, so the default turns off with
        // it. An explicit answer (set in the dialog) is kept.
        if self.kind == SessionKind::Ssh {
            if self.legacy_compat && self.auto_sftp.is_none() {
                self.auto_sftp = Some(false);
            }
        } else {
            self.auto_sftp = None;
        }
    }

    /// Whether an SSH shell session should offer SFTP to the Filer. Only
    /// meaningful for `SessionKind::Ssh`; `None` is the default (on).
    pub fn auto_sftp_enabled(&self) -> bool {
        self.auto_sftp != Some(false)
    }

    /// The Shell field with surrounding whitespace removed, or the platform's
    /// default shell when it is empty. A blank field is "use the default" so
    /// clearing it never tries to spawn a program called "".
    pub fn shell_command_line(&self) -> String {
        self.shell
            .as_deref()
            .map(str::trim)
            .filter(|shell| !shell.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(default_shell)
    }

    /// The `ssh > host:port` style descriptor shown in the address bar.
    pub fn address(&self) -> String {
        match self.kind {
            SessionKind::Local => self.shell_command_line(),
            SessionKind::Ssh => format!(
                "{}:{}",
                self.host.as_deref().unwrap_or("localhost"),
                self.port.unwrap_or(22)
            ),
            SessionKind::Ftp => format!(
                "{}:{}",
                self.host.as_deref().unwrap_or("localhost"),
                self.port.unwrap_or(21)
            ),
            SessionKind::Sftp => format!(
                "{}:{}",
                self.host.as_deref().unwrap_or("localhost"),
                self.port.unwrap_or(22)
            ),
            SessionKind::Telnet => format!(
                "{}:{}",
                self.host.as_deref().unwrap_or("localhost"),
                self.port.unwrap_or(23)
            ),
            SessionKind::Serial => format!(
                "{}@{}",
                self.port_name.as_deref().unwrap_or("-"),
                self.baud_rate.unwrap_or(115_200)
            ),
        }
    }

    pub fn protocol(&self) -> &'static str {
        match self.kind {
            SessionKind::Local => "shell",
            SessionKind::Ssh => "ssh",
            SessionKind::Ftp => "ftp",
            SessionKind::Sftp => "sftp",
            SessionKind::Serial => "serial",
            SessionKind::Telnet => "telnet",
        }
    }
}

/// A user-defined folder in the Session panel. Groups belong to one session
/// kind and may nest under another group of the same kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionGroup {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub kind: SessionKind,
    /// Enclosing group, or `None` for a group directly under the kind heading.
    #[serde(default)]
    pub parent_id: Option<String>,
}

/// A live session, as the frontend sees it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: String,
    pub profile_id: Option<String>,
    pub name: String,
    pub kind: SessionKind,
    pub protocol: String,
    pub address: String,
    pub color: Option<String>,
    /// Whether the Filer pane can browse this session's remote filesystem.
    pub supports_remote_files: bool,
}

/// An SSH host whose key no longer matches the one recorded for it in
/// `known_hosts`. The frontend shows this to the user, who may accept the new
/// key (see `accept_host_key`) and reconnect.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyChange {
    /// One-shot id of this reported change. `accept_host_key` names only
    /// this id, so the key written to `known_hosts` is the one this process
    /// saw during the handshake, never one the webview supplies.
    pub id: String,
    pub host: String,
    pub port: u16,
    /// Algorithm name of the key the server presented, e.g. `ssh-ed25519`.
    pub key_type: String,
    /// `SHA256:…` fingerprint of that key, for the user to verify.
    pub fingerprint: String,
    /// The presented key as an OpenSSH public key line; accepting records
    /// exactly this key, not whatever the server sends next time.
    pub public_key: String,
    /// Path of the `known_hosts` file holding the conflicting entry.
    pub known_hosts: String,
    /// Line of the conflicting entry in that file.
    pub line: usize,
    /// One-line explanation for the terminal.
    pub message: String,
}

/// One question in a keyboard-interactive challenge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthPromptField {
    /// The server's wording, e.g. `Verification code:`.
    pub prompt: String,
    /// Whether what the user types may be shown; false for secrets.
    pub echo: bool,
}

/// A round of questions an SSH server asked while authenticating a session
/// (RFC 4256's `keyboard-interactive`, the usual carrier for MFA). The
/// frontend collects the answers and hands them back to `answer_auth_prompt`
/// under the same `id`; nothing typed here is ever saved.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthPrompt {
    /// Identifies this round to `answer_auth_prompt`.
    pub id: String,
    /// The session being opened, so the dialog can name its tab.
    pub session_id: String,
    /// `host:port` of the hop asking; a jump host has its own challenges.
    pub address: String,
    pub username: String,
    /// Server-supplied title for the round; usually empty.
    pub name: String,
    /// Server-supplied text shown above the questions; usually empty.
    pub instructions: String,
    pub prompts: Vec<AuthPromptField>,
}

/// What `open_session` produced: a live session, or a decision the user has
/// to make before one can be opened.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum OpenSessionOutcome {
    Connected { info: SessionInfo },
    HostKeyChanged { change: HostKeyChange },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineEnding {
    None,
    Lf,
    Crlf,
}

/// One remembered shell command, used for inline suggestions while typing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandHistoryEntry {
    pub command: String,
    /// `protocol:address` of the session the command ran in, so suggestions
    /// can prefer commands seen on the same host.
    pub host: String,
    pub count: u32,
    /// Unix milliseconds of the most recent use.
    pub last_used: i64,
}

/// Where a saved Sender command is listed. The Sender shows the union of
/// `Global`, the active tab's session kind, its group chain and its profile;
/// a scope only decides what is listed, never where a command may be sent.
/// A command scoped to a profile or group belongs to it and is deleted with
/// it (`Store::delete` / `Store::delete_group`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[derive(Default)]
pub enum CommandScope {
    #[default]
    Global,
    Kind {
        kind: SessionKind,
    },
    Group {
        id: String,
    },
    Profile {
        id: String,
    },
}

/// A reusable command shown as a tag in the Sender pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedCommand {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub text: String,
    pub ending: LineEnding,
    /// Missing in files written before scopes existed: those tags are global.
    #[serde(default)]
    pub scope: CommandScope,
    /// The tag's tint, a palette name the frontend owns (`senderColors.ts`);
    /// absent for the default look. Kept as a string so a name this build
    /// does not know loads as an untinted tag instead of failing the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// Marker every exported data file carries, so a stray JSON file is refused
/// before anything is merged.
pub const APP_DATA_APP: &str = "EdgeTerm";
/// Layout version of the export file. Bump it when a change would make an
/// older build misread a newer file; builds refuse files newer than they know.
/// 1: initial layout. 2: Sender commands carry a `scope`. 3: Sender
/// commands no longer carry a `format` (hex sending was removed; a `format`
/// in an older file is ignored and the command is sent as text).
pub const APP_DATA_FORMAT: u32 = 3;
/// File extension (without the dot) every data file carries. Export appends
/// it and import refuses anything else, so a data file is recognisable before
/// it is opened; the contents are still plain JSON.
pub const APP_DATA_EXTENSION: &str = "edgeterm";

/// One export / import file: saved sessions with their groups and Sender
/// tags, or the frontend's settings alone — the two are exported and
/// imported separately, so a file carries only the section its menu entry
/// asked for. Session passwords and key passphrases are never part of it —
/// see `Store::snapshot` and `Store::import_data`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppData {
    pub app: String,
    pub format: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exported_at: Option<String>,
    /// Frontend preferences (theme, fonts, panels…); opaque to the backend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<serde_json::Value>,
    #[serde(default)]
    pub profiles: Vec<SessionProfile>,
    #[serde(default)]
    pub groups: Vec<SessionGroup>,
    #[serde(default)]
    pub sender_commands: Vec<SavedCommand>,
}

/// How many entries an export wrote or an import merged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSummary {
    pub profiles: usize,
    pub groups: usize,
    pub sender_commands: usize,
    /// Sender tags an import left out because the library was already full.
    pub skipped_sender_commands: usize,
}

/// What a copy into the Filer's local folder actually did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEditPath {
    pub path: String,
    /// True when an unchanged watched copy already exists and must be
    /// opened directly rather than downloaded over.
    pub reuse: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalCopySummary {
    pub files: u32,
    /// Files whose source and destination are the same path, so there was
    /// nothing to do: the item was dropped on the folder it already lives in.
    pub skipped: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    /// Unix seconds.
    pub modified: Option<i64>,
    pub permissions: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirListing {
    pub path: String,
    pub entries: Vec<FileEntry>,
}

/// Metadata needed to offer a local file through ZMODEM. The file contents
/// travel through separate bounded chunk commands so large files are never
/// materialized in one IPC message.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZmodemFileInfo {
    pub name: String,
    pub size: u64,
    /// Unix seconds.
    pub modified: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialPortDesc {
    pub port_name: String,
    pub port_type: String,
    pub description: Option<String>,
}

/// Splits the Shell field into a program and its arguments, so a profile can
/// start `wsl.exe -d Ubuntu` or `pwsh -NoLogo` rather than only a bare
/// program name. Words are separated by whitespace and double quotes group a
/// word containing spaces (`"C:\Program Files\PowerShell\7\pwsh.exe"`).
///
/// On Unix single quotes and backslash escapes work as in a POSIX shell. On
/// Windows a backslash is an ordinary path character and `'` is not a quote
/// in cmd, so only double quotes group there, as in `CommandLineToArgvW`.
/// An unterminated quote is an error rather than a silently different
/// command line. The result is never empty for a non-blank input.
pub fn split_command_line(line: &str, windows: bool) -> std::result::Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    // Set once a quote opened, so `""` still yields an (empty) argument.
    let mut in_word = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        None => return Err("unterminated \" quote in shell command".into()),
                        Some('"') => break,
                        Some('\\') if !windows => match chars.next() {
                            // Only the characters a POSIX shell lets a
                            // backslash escape inside double quotes.
                            Some(next @ ('"' | '\\' | '$' | '`')) => word.push(next),
                            Some(next) => {
                                word.push('\\');
                                word.push(next);
                            }
                            None => return Err("unterminated \" quote in shell command".into()),
                        },
                        Some(inner) => word.push(inner),
                    }
                }
            }
            '\'' if !windows => {
                in_word = true;
                loop {
                    match chars.next() {
                        None => return Err("unterminated ' quote in shell command".into()),
                        Some('\'') => break,
                        Some(inner) => word.push(inner),
                    }
                }
            }
            '\\' if !windows => match chars.next() {
                Some(next) => {
                    in_word = true;
                    word.push(next);
                }
                None => return Err("trailing backslash in shell command".into()),
            },
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    if words.is_empty() {
        return Err("empty shell command".into());
    }
    Ok(words)
}

pub fn default_shell() -> String {
    #[cfg(windows)]
    {
        std::env::var("COMSPEC").unwrap_or_else(|_| "powershell.exe".to_string())
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string())
    }
}
