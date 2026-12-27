use std::fmt::{self, Display};

/// What kind of failure this is.
///
/// The message is still the payload that crosses IPC — a plain string is all
/// the frontend can act on — but local code and the log can tell a cancelled
/// dialog from a protocol rejection or a disk failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// Trying again may succeed.
    Retry,
    /// The user declined, or closed a dialog.
    Cancelled,
    /// The wire protocol or its peer refused something.
    Protocol,
    /// The environment: IO, permissions, a missing file.
    Environment,
    /// Anything else; the message says what happened.
    Other,
}

/// Stable identifiers for errors EdgeTerm produces itself.
///
/// `template` is the English fallback text and the locale key; each `{name}`
/// placeholder is filled from `AppError::params` in order. Errors coming from
/// the operating system or a third-party library keep `External` and their
/// original detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    External,
    EmptyImportData,
    HostKeyDecisionStale,
    UnsupportedImageFormat,
    NotAFile,
    ImageTooLarge,
    InvalidBackgroundImageName,
    UnexpectedSftpResponse,
    NotRegularDataFile,
    DataFileTooLarge,
    InvalidUtf8Json,
    DataFileMissingFormat,
    NotEdgeTermDataFile,
    RefuseDeleteFilesystemRoot,
    CopyProgressTooLarge,
    AuthPromptStale,
    CannotAskVerification,
    VerificationWaitTimeout,
    AuthenticationCancelled,
    ShellNoProcess,
    CwdUnsupportedWindows,
    FtpMissingHost,
    SessionClosed,
    RefuseDeleteRemoteRoot,
    FtpProgressTooLarge,
    OnlyRegularFilesUpload,
    SessionClosedBeforeRequest,
    SerialMissingPort,
    KnownHostsNoHome,
    SessionDifferentServer,
    SharedConnectionDown,
    ConnectionAttemptCancelled,
    SshServerStoppedResponding,
    SshMissingHost,
    SshMissingUsername,
    SessionOpeningCancelled,
    SshAuthTimeout,
    PublicKeyNeedsPath,
    AgentNoIdentities,
    SshChannelWriteTimeout,
    SftpChannelRejected,
    SftpSubsystemMissing,
    RemoteProgressTooLarge,
    TelnetMissingHost,
    LocalProgressTooLarge,
    TransferCancelled,
    TransferAccessDenied,
    TransferMustBeFileOrFolder,
    TransferRefuseSymlink,
    JumpChainLoop,
    JumpHostSessionMissing,
    SessionNoLongerExists,
    GroupNameEmpty,
    GroupKindChange,
    GroupContainsItself,
    ParentGroupMissing,
    GroupKindMismatch,
    GroupMoveIntoSelf,
    ConfigDirNoParent,
    RandomUnavailable,
    InvalidVaultKey,
    EncryptCredentialsFailed,
    CredentialsNewerCipher,
    CredentialsBadNonce,
    CredentialsCannotOpen,
    CredentialsCorrupt,
    StoreWriterStopped,
    NotEdgeTermDataFileDetail,
    ConnectionClosed,
    FtpConnectionTaskFailed,
    SerialClosePanicked,
    CannotReadImage,
    CannotCreateImageDirectory,
    CannotCopyImage,
    CannotRemoveImage,
    ExpectedDataFileExtension,
    DataFileTooLargeLimit,
    SourceHasNoName,
    CopyIntoItself,
    NotFileOrFolder,
    NotAFolder,
    PathNamesNoFolder,
    ShownFolderChanged,
    CannotVerifyShownFolder,
    FilerNotShown,
    PathNotAbsolute,
    PathContainsParent,
    CwdReadFailed,
    CwdUnsupportedPlatform,
    CwdQueryFailed,
    CwdNoShellFound,
    CwdNoSshConnection,
    CwdForegroundUninspectable,
    CwdQueryExitStatus,
    CwdNoAnswer,
    UnknownConnectionError,
    HandshakePaddedKey,
    HandshakeNoCommonKex,
    HandshakeNoCommonKey,
    HandshakeNoCommonCipher,
    HandshakeNoCommonMac,
    HandshakeNoCommonCompression,
    HandshakeLegacyHint,
    KnownHostPathNotDirectory,
    KnownHostLineIo,
    KnownHostUnsupportedMarker,
    KnownHostIncomplete,
    KnownHostInvalidKey,
    KnownHostReadParse,
    HostKeyRevoked,
    HostCertCriticalOptions,
    HostCertAuthorityMismatch,
    KnownHostUnwritable,
    FtpNoWelcome,
    FtpAuthFailed,
    FtpBinaryRefused,
    FtpNoWorkingDir,
    FtpHostUnresolved,
    FtpConnectFailed,
    FtpAskWorkingDirFailed,
    FtpReturnOriginalFailed,
    CreateRemoteFolderFailed,
    RemotePathIsFolderNotFile,
    MoveRemoteFileAsideFailed,
    ReplaceRemoteFileFailed,
    CommitUploadedFileFailed,
    InputQueueTooLarge,
    SessionNotOpen,
    SessionBusy,
    SessionTerminated,
    SessionClosedBeforeBinary,
    NoRemoteFilesystem,
    NoShellCwd,
    NoBinaryTerminalData,
    CreateRecordingFolderFailed,
    StartRecordingThreadFailed,
    CreateRecordingFailed,
    RecordingNameExhausted,
    SerialOpenFailed,
    CannotReadPath,
    CannotUpdatePath,
    InvalidHostKey,
    CannotEncodeHostKey,
    HandshakeTimeout,
    HandshakeTimeoutVia,
    JumpHostUnreachable,
    JumpHostTunnelTimeout,
    HostKeyCheckFailed,
    HostKeyCheckFailedVia,
    SshUnreachable,
    SshUnreachableVia,
    SshChannelLimitRefused,
    SshSessionChannelRejected,
    SshRequestRefused,
    SshChannelClosedBeforeAnswer,
    SshRequestTimedOut,
    CannotLoadPath,
    AuthCancelledForUser,
    AnotherAuthFactorRequired,
    AgentIdentityRejected,
    AuthenticationFailed,
    VerificationResponseRejected,
    TooManyAuthRounds,
    AgentNoUsableIdentities,
    AgentAuthFailed,
    AgentUnreachable,
    WindowsAgentUnreachable,
    RemoteCwdTimeout,
    SftpSubsystemRefused,
    LocalFolderPreparationFailed,
    DownloadSizeMismatch,
    LocalFileCommitFailed,
    LocalFolderScanFailed,
    RemotePathNotFolder,
    RemoteCommitTaskStopped,
    TelnetConnectTimeout,
    TelnetConnectFailed,
    UnsafeRemoteLocalName,
    RefuseDownloadSymlink,
    LocalPathNotFolder,
    RefuseReplaceLocalSymlink,
    LocalPathNotRegularFile,
    TransferTargetNoParent,
    InvalidTransferTarget,
    RemoteTargetNoParent,
    InvalidRemoteTarget,
    LocalNameNotUnicode,
    LocalNameNotSendable,
    TransferAccessDetail,
    NotRegularFile,
    FileNoUsableName,
    ZmodemReadLengthInvalid,
    RefuseWriteThroughLink,
    ZmodemWriteChunkTooLarge,
    JumpChainTooLong,
    JumpHostNotSsh,
    SavedCommandLimit,
    DataFileFromNewerVersion,
    CredentialsBadField,
    ManualRecoveryNeeded,
}

impl ErrorCode {
    /// English fallback text, also used as the locale key.
    pub fn template(self) -> &'static str {
        match self {
            Self::External => "",
            Self::EmptyImportData => {
                "the file contains no sessions: use Import Settings for a settings file"
            }
            Self::HostKeyDecisionStale => "this host key change is no longer waiting for a decision",
            Self::UnsupportedImageFormat => "unsupported image format",
            Self::NotAFile => "not a file",
            Self::ImageTooLarge => "image is larger than 8 MB",
            Self::InvalidBackgroundImageName => "invalid background image name",
            Self::UnexpectedSftpResponse => "unexpected sftp response",
            Self::NotRegularDataFile => "not a regular EdgeTerm data file",
            Self::DataFileTooLarge => "EdgeTerm data file is too large",
            Self::InvalidUtf8Json => "not an EdgeTerm data file: expected UTF-8 JSON",
            Self::DataFileMissingFormat => "not an EdgeTerm data file: missing format",
            Self::NotEdgeTermDataFile => "not an EdgeTerm data file",
            Self::RefuseDeleteFilesystemRoot => "refusing to delete a filesystem root",
            Self::CopyProgressTooLarge => "folder is too large to report copy progress",
            Self::AuthPromptStale => "this authentication prompt is no longer waiting for an answer",
            Self::CannotAskVerification => "cannot ask for the server's verification response",
            Self::VerificationWaitTimeout => {
                "timed out waiting for the answer to the server's authentication prompt"
            }
            Self::AuthenticationCancelled => "authentication cancelled",
            Self::ShellNoProcess => "the shell has no process to inspect",
            Self::CwdUnsupportedWindows => {
                "reading a shell's working directory is not supported on Windows yet"
            }
            Self::FtpMissingHost => "ftp session is missing a host",
            Self::SessionClosed => "session closed",
            Self::RefuseDeleteRemoteRoot => "refusing to delete the remote root",
            Self::FtpProgressTooLarge => "FTP folder is too large to report transfer progress",
            Self::OnlyRegularFilesUpload => "only regular files can be uploaded",
            Self::SessionClosedBeforeRequest => "session closed before the request completed",
            Self::SerialMissingPort => "serial session is missing a port name",
            Self::KnownHostsNoHome => "cannot locate ~/.ssh/known_hosts: no home directory",
            Self::SessionDifferentServer => "that session is connected to a different server",
            Self::SharedConnectionDown => "the connection this session would share has gone down",
            Self::ConnectionAttemptCancelled => "connection attempt cancelled",
            Self::SshServerStoppedResponding => "the SSH server stopped responding",
            Self::SshMissingHost => "session is missing a host",
            Self::SshMissingUsername => "session is missing a username",
            Self::SessionOpeningCancelled => "session opening cancelled",
            Self::SshAuthTimeout => "the SSH server did not answer authentication in time",
            Self::PublicKeyNeedsPath => "public-key auth needs a private key path",
            Self::AgentNoIdentities => "the ssh agent holds no identities",
            Self::SshChannelWriteTimeout => "timed out writing to the SSH channel",
            Self::SftpChannelRejected => "the server did not accept an sftp channel",
            Self::SftpSubsystemMissing => "the server does not offer the sftp subsystem",
            Self::RemoteProgressTooLarge => "remote folder is too large to report transfer progress",
            Self::TelnetMissingHost => "telnet session is missing a host",
            Self::LocalProgressTooLarge => "local folder is too large to report transfer progress",
            Self::TransferCancelled => "transfer cancelled",
            Self::TransferAccessDenied => "a transfer may only use a path chosen in the file dialog",
            Self::TransferMustBeFileOrFolder => {
                "a transfer may only use a file or folder chosen in the file dialog"
            }
            Self::TransferRefuseSymlink => "refusing to transfer through a local symbolic link",
            Self::JumpChainLoop => "the jump host chain loops back on itself",
            Self::JumpHostSessionMissing => "the jump host session no longer exists",
            Self::SessionNoLongerExists => "the session no longer exists",
            Self::GroupNameEmpty => "group name cannot be empty",
            Self::GroupKindChange => "a group cannot change its session kind",
            Self::GroupContainsItself => "a group cannot contain itself",
            Self::ParentGroupMissing => "parent group does not exist",
            Self::GroupKindMismatch => {
                "a group can only be nested under a group of the same session kind"
            }
            Self::GroupMoveIntoSelf => "a group cannot be moved into one of its own subgroups",
            Self::ConfigDirNoParent => "config directory has no parent",
            Self::RandomUnavailable => "random number generator unavailable",
            Self::InvalidVaultKey => "invalid vault key",
            Self::EncryptCredentialsFailed => "failed to encrypt credentials",
            Self::CredentialsNewerCipher => {
                "credentials.json was written by a newer EdgeTerm (unknown cipher)"
            }
            Self::CredentialsBadNonce => "credentials.json is corrupt: bad nonce",
            Self::CredentialsCannotOpen => {
                "credentials.json cannot be opened on this machine or account"
            }
            Self::CredentialsCorrupt => "credentials.json is corrupt",
            Self::StoreWriterStopped => "the store writer stopped",
            Self::NotEdgeTermDataFileDetail => "not an EdgeTerm data file: {error}",
            Self::ConnectionClosed => "connection for {id} was closed",
            Self::FtpConnectionTaskFailed => "ftp connection task failed: {error}",
            Self::SerialClosePanicked => "serial session {id} panicked while closing",
            Self::CannotReadImage => "cannot read image: {error}",
            Self::CannotCreateImageDirectory => "cannot create image directory: {error}",
            Self::CannotCopyImage => "cannot copy image: {error}",
            Self::CannotRemoveImage => "cannot remove image: {error}",
            Self::ExpectedDataFileExtension => {
                "not an EdgeTerm data file: expected a .{extension} file"
            }
            Self::DataFileTooLargeLimit => "EdgeTerm data file is larger than {size} MiB",
            Self::SourceHasNoName => "{path} has no name to copy under",
            Self::CopyIntoItself => "cannot copy {path} into itself",
            Self::NotFileOrFolder => "{path} is neither a file nor a folder",
            Self::NotAFolder => "{path} is not a folder",
            Self::PathNamesNoFolder => "{path} names no folder",
            Self::ShownFolderChanged => {
                "the shown folder {path} changed identity (now {real}); open it again before continuing"
            }
            Self::CannotVerifyShownFolder => "cannot verify the shown folder {path}: {error}",
            Self::FilerNotShown => "the Filer has not shown {path}; open it first",
            Self::PathNotAbsolute => "{path} is not an absolute path",
            Self::PathContainsParent => "{path} must not contain '..'",
            Self::CwdReadFailed => "cannot read the working directory of process {pid}: {error}",
            Self::CwdUnsupportedPlatform => {
                "reading the working directory of process {pid} is not supported on this platform"
            }
            Self::CwdQueryFailed => {
                "{reason}; a shell that reports its directory with OSC 7 is answered everywhere"
            }
            Self::CwdNoShellFound => {
                "no shell of this connection was found on the server{detail}; a shell that reports its directory with OSC 7 is answered everywhere"
            }
            Self::CwdNoSshConnection => {
                "the server did not set SSH_CONNECTION, so the shell cannot be located{detail}; a shell that reports its directory with OSC 7 is answered everywhere"
            }
            Self::CwdForegroundUninspectable => {
                "the foreground process cannot be inspected (running as another user via sudo / su?){detail}; a shell that reports its directory with OSC 7 is answered everywhere"
            }
            Self::CwdQueryExitStatus => {
                "the directory query exited with status {status}{detail}; a shell that reports its directory with OSC 7 is answered everywhere"
            }
            Self::CwdNoAnswer => {
                "the server sent no answer{detail}; a shell that reports its directory with OSC 7 is answered everywhere"
            }
            Self::UnknownConnectionError => "unknown connection error",
            Self::HandshakePaddedKey => {
                "the device's host key uses a non-standard `mpint` encoding (RFC 4251) — tick \"Legacy device compatibility\" on the session's SSH settings"
            }
            Self::HandshakeNoCommonKex => {
                "no key exchange method in common with the server, which offers only: {offered}{hint}"
            }
            Self::HandshakeNoCommonKey => {
                "no host key algorithm in common with the server, which offers only: {offered}{hint}"
            }
            Self::HandshakeNoCommonCipher => {
                "no cipher in common with the server, which offers only: {offered}{hint}"
            }
            Self::HandshakeNoCommonMac => {
                "no MAC in common with the server, which offers only: {offered}{hint}"
            }
            Self::HandshakeNoCommonCompression => {
                "no compression method in common with the server, which offers only: {offered}{hint}"
            }
            Self::HandshakeLegacyHint => {
                "; the device speaks only algorithms behind the legacy opt-in — tick \"Legacy device compatibility\" on the session's SSH settings"
            }
            Self::KnownHostPathNotDirectory => "{path} is not a directory",
            Self::KnownHostLineIo => "line {line}: {error}",
            Self::KnownHostUnsupportedMarker => {
                "line {line} uses an unsupported known_hosts marker"
            }
            Self::KnownHostIncomplete => "line {line} for {host} is incomplete; fix or remove it",
            Self::KnownHostInvalidKey => "line {line} for {host} has an invalid key: {error}",
            Self::KnownHostReadParse => "{path} cannot be read or parsed: {error}",
            Self::HostKeyRevoked => "the key presented by {address} is revoked in {path}",
            Self::HostCertCriticalOptions => {
                "the host certificate for {address} has critical options EdgeTerm does not enforce"
            }
            Self::HostCertAuthorityMismatch => {
                "{path} has a certificate-authority entry for {address}, but the presented certificate was not valid for this host"
            }
            Self::KnownHostUnwritable => "{path} cannot be written: {error}",
            Self::FtpNoWelcome => "ftp server did not send a welcome response: {error}",
            Self::FtpAuthFailed => "ftp authentication failed for {username}: {error}",
            Self::FtpBinaryRefused => "ftp server refused binary transfer mode: {error}",
            Self::FtpNoWorkingDir => "ftp server did not report a working directory: {error}",
            Self::FtpHostUnresolved => "ftp host {host} did not resolve to an address",
            Self::FtpConnectFailed => "cannot connect to ftp server {host}:{port}: {error}",
            Self::FtpAskWorkingDirFailed => {
                "cannot ask the server for its working directory: {error}"
            }
            Self::FtpReturnOriginalFailed => "cannot return to {original} on the server: {error}",
            Self::CreateRemoteFolderFailed => "cannot create remote folder {path}: {error}",
            Self::RemotePathIsFolderNotFile => "remote path is a folder, not a file: {path}",
            Self::MoveRemoteFileAsideFailed => {
                "cannot move the previous remote file aside: {response}"
            }
            Self::ReplaceRemoteFileFailed => {
                "cannot replace {remote}: {error}; restoring the previous file also failed: {restore}; the old file remains at {backup}"
            }
            Self::CommitUploadedFileFailed => {
                "cannot commit the uploaded file to {remote}: {error}"
            }
            Self::InputQueueTooLarge => "refusing to queue {bytes} bytes of input at once",
            Self::SessionNotOpen => "session {id} is not open",
            Self::SessionBusy => "session {id} is busy; the command was not queued",
            Self::SessionTerminated => "session {id} has terminated",
            Self::SessionClosedBeforeBinary => "session {id} closed before writing binary data",
            Self::NoRemoteFilesystem => "{kind} sessions have no remote filesystem",
            Self::NoShellCwd => "{kind} sessions have no shell working directory",
            Self::NoBinaryTerminalData => "{kind} session does not accept binary terminal data",
            Self::CreateRecordingFolderFailed => {
                "cannot create the recording folder {path}: {error}"
            }
            Self::StartRecordingThreadFailed => "cannot start the recording thread: {error}",
            Self::CreateRecordingFailed => "cannot create the recording {path}: {error}",
            Self::RecordingNameExhausted => {
                "cannot create a recording in {path}: too many files of the same second"
            }
            Self::SerialOpenFailed => "cannot open {port}: {error}",
            Self::CannotReadPath => "cannot read {path}: {error}",
            Self::CannotUpdatePath => "cannot update {path}: {error}",
            Self::InvalidHostKey => "invalid host key: {error}",
            Self::CannotEncodeHostKey => "cannot encode host key: {error}",
            Self::HandshakeTimeout => {
                "{address} did not complete the SSH handshake within {seconds}s; the device stopped responding mid-negotiation"
            }
            Self::HandshakeTimeoutVia => {
                "{address} did not complete the SSH handshake within {seconds}s via {via}; the device stopped responding mid-negotiation"
            }
            Self::JumpHostUnreachable => "jump host {via} cannot reach {address}: {error}",
            Self::JumpHostTunnelTimeout => {
                "jump host {via} did not answer the tunnel request in time"
            }
            Self::HostKeyCheckFailed => "cannot check the host key of {address}: {detail}",
            Self::HostKeyCheckFailedVia => {
                "cannot check the host key of {address} via {via}: {detail}"
            }
            Self::SshUnreachable => "cannot reach {address}: {reason}",
            Self::SshUnreachableVia => "cannot reach {address} via {via}: {reason}",
            Self::SshChannelLimitRefused => {
                "the server refused another channel on this connection (sshd limits them with MaxSessions, 10 by default): {error}"
            }
            Self::SshSessionChannelRejected => {
                "the server did not accept a session channel: {error}"
            }
            Self::SshRequestRefused => "the SSH server refused the {request} request",
            Self::SshChannelClosedBeforeAnswer => {
                "the SSH channel closed before answering the {request} request"
            }
            Self::SshRequestTimedOut => "the server did not answer the {request} request in time",
            Self::CannotLoadPath => "cannot load {path}: {error}",
            Self::AuthCancelledForUser => "authentication for {username} was cancelled",
            Self::AnotherAuthFactorRequired => {
                "the {method} was accepted for {username}, but the server requires another authentication factor and offers only: {remaining}"
            }
            Self::AgentIdentityRejected => {
                "no identity in the ssh agent was accepted for {username}"
            }
            Self::AuthenticationFailed => "authentication failed for {username} ({method})",
            Self::VerificationResponseRejected => {
                "the server rejected the verification response for {username}"
            }
            Self::TooManyAuthRounds => {
                "the server asked {username} for more than {rounds} rounds of verification"
            }
            Self::AgentNoUsableIdentities => "the ssh agent has no usable identities: {error}",
            Self::AgentAuthFailed => "agent authentication failed: {error}",
            Self::AgentUnreachable => "cannot reach the ssh agent: {error}",
            Self::WindowsAgentUnreachable => {
                "cannot reach a Windows SSH agent (OpenSSH: {named_pipe}; Pageant: {pageant})"
            }
            Self::RemoteCwdTimeout => {
                "the server did not answer the working-directory query within {seconds}s"
            }
            Self::SftpSubsystemRefused => "the server refused the sftp subsystem: {error}",
            Self::LocalFolderPreparationFailed => "local folder preparation failed: {error}",
            Self::DownloadSizeMismatch => {
                "remote file changed during download: expected {expected} bytes, received {received}; the previous local file was kept"
            }
            Self::LocalFileCommitFailed => "local file commit failed: {error}",
            Self::LocalFolderScanFailed => "local folder scan failed: {error}",
            Self::RemotePathNotFolder => "remote path is not a folder: {path}",
            Self::RemoteCommitTaskStopped => {
                "remote commit task stopped; inspect {backup} before retrying {remote}"
            }
            Self::TelnetConnectTimeout => "connecting to {host}:{port} timed out",
            Self::TelnetConnectFailed => "cannot connect to {host}:{port}: {error}",
            Self::UnsafeRemoteLocalName => {
                "remote item has an unsafe local filename: {name}"
            }
            Self::RefuseDownloadSymlink => {
                "refusing to download through local symlink: {path}"
            }
            Self::LocalPathNotFolder => "local path is not a folder: {path}",
            Self::RefuseReplaceLocalSymlink => "refusing to replace local symlink: {path}",
            Self::LocalPathNotRegularFile => "local path is not a regular file: {path}",
            Self::TransferTargetNoParent => "transfer target has no parent folder: {path}",
            Self::InvalidTransferTarget => "invalid transfer target: {path}",
            Self::RemoteTargetNoParent => "remote target has no parent directory: {path}",
            Self::InvalidRemoteTarget => "invalid remote target: {path}",
            Self::LocalNameNotUnicode => "local file name is not valid Unicode: {path}",
            Self::LocalNameNotSendable => "local file name cannot be sent to the server: {name}",
            Self::TransferAccessDetail => {
                "a transfer may only use a path chosen in the file dialog: {error}"
            }
            Self::NotRegularFile => "not a regular file: {path}",
            Self::FileNoUsableName => "file has no usable name: {path}",
            Self::ZmodemReadLengthInvalid => {
                "ZMODEM read length must be between 1 and {size} bytes"
            }
            Self::RefuseWriteThroughLink => "refusing to write through the link at {path}",
            Self::ZmodemWriteChunkTooLarge => "ZMODEM write chunk exceeds {size} bytes",
            Self::JumpChainTooLong => "the jump host chain is longer than {hops} hops",
            Self::JumpHostNotSsh => "the jump host session \"{name}\" is not an SSH session",
            Self::SavedCommandLimit => "saved command limit is {limit}",
            Self::DataFileFromNewerVersion => {
                "this data file was written by a newer EdgeTerm (format {found} > {supported})"
            }
            Self::CredentialsBadField => "credentials.json is corrupt: bad {field}",
            Self::ManualRecoveryNeeded => {
                "{path} needs manual recovery before EdgeTerm can save; move or repair the unreadable file first"
            }
        }
    }
}

/// A flat, display-oriented error with a stable code and ordered arguments.
#[derive(Debug, Clone)]
pub struct AppError {
    message: String,
    kind: ErrorKind,
    code: ErrorCode,
    params: Vec<String>,
}

impl AppError {
    pub fn new(msg: impl Display) -> Self {
        let message = msg.to_string();
        let (code, params) = classify_message(&message);
        Self {
            message,
            kind: ErrorKind::Other,
            code,
            params,
        }
    }

    pub fn cancelled(msg: impl Display) -> Self {
        let message = msg.to_string();
        let (code, params) = classify_message(&message);
        Self {
            message,
            kind: ErrorKind::Cancelled,
            code,
            params,
        }
    }

    pub fn retry(msg: impl Display) -> Self {
        let message = msg.to_string();
        let (code, params) = classify_message(&message);
        Self {
            message,
            kind: ErrorKind::Retry,
            code,
            params,
        }
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The stable code for errors EdgeTerm produces itself.
    pub fn code(&self) -> ErrorCode {
        self.code
    }

    /// The ordered values for the `{name}` placeholders of `code().template()`.
    pub fn params(&self) -> &[String] {
        &self.params
    }

    /// The message on its own, for the places that wrap an error into a
    /// longer one.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for AppError {}

impl serde::Serialize for AppError {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.message())
    }
}

pub type Result<T> = std::result::Result<T, AppError>;

/// `map_err(err)` adapter for any foreign error type.
pub fn err<E: Display>(e: E) -> AppError {
    AppError::new(e)
}

macro_rules! from_display {
    ($kind:ident: $($t:ty),* $(,)?) => {
        $(impl From<$t> for AppError {
            fn from(e: $t) -> Self {
                let message = e.to_string();
                let (code, params) = classify_message(&message);
                Self {
                    message,
                    kind: ErrorKind::$kind,
                    code,
                    params,
                }
            }
        })*
    };
}

// The kinds follow the source: the operating system refused something, a peer
// or protocol did, or the error is one of ours.
from_display!(Environment: std::io::Error);
from_display!(
    Protocol:
        russh::Error,
        russh::keys::Error,
        russh_sftp::client::error::Error,
        suppaftp::FtpError,
        serialport::Error,
);
from_display!(Other: std::num::ParseIntError, serde_json::Error);

impl From<String> for AppError {
    fn from(e: String) -> Self {
        AppError::new(e)
    }
}

impl From<&str> for AppError {
    fn from(e: &str) -> Self {
        AppError::new(e)
    }
}

/// Classifies a core message into its structured code and ordered arguments.
/// Unrecognized messages (OS and library details) keep `External`.
pub fn classify_message(message: &str) -> (ErrorCode, Vec<String>) {
    if let Some(code) = static_code(message) {
        return (code, Vec::new());
    }
    dynamic_code(message).unwrap_or((ErrorCode::External, Vec::new()))
}

fn static_code(message: &str) -> Option<ErrorCode> {
    Some(match message {
        "the file contains no sessions: use Import Settings for a settings file" => {
            ErrorCode::EmptyImportData
        }
        "this host key change is no longer waiting for a decision" => {
            ErrorCode::HostKeyDecisionStale
        }
        "unsupported image format" => ErrorCode::UnsupportedImageFormat,
        "not a file" => ErrorCode::NotAFile,
        "image is larger than 8 MB" => ErrorCode::ImageTooLarge,
        "invalid background image name" => ErrorCode::InvalidBackgroundImageName,
        "unexpected sftp response" => ErrorCode::UnexpectedSftpResponse,
        "not a regular EdgeTerm data file" => ErrorCode::NotRegularDataFile,
        "EdgeTerm data file is too large" => ErrorCode::DataFileTooLarge,
        "not an EdgeTerm data file: expected UTF-8 JSON" => ErrorCode::InvalidUtf8Json,
        "not an EdgeTerm data file: missing format" => ErrorCode::DataFileMissingFormat,
        "not an EdgeTerm data file" => ErrorCode::NotEdgeTermDataFile,
        "refusing to delete a filesystem root" => ErrorCode::RefuseDeleteFilesystemRoot,
        "folder is too large to report copy progress" => ErrorCode::CopyProgressTooLarge,
        "this authentication prompt is no longer waiting for an answer" => {
            ErrorCode::AuthPromptStale
        }
        "cannot ask for the server's verification response" => ErrorCode::CannotAskVerification,
        "timed out waiting for the answer to the server's authentication prompt" => {
            ErrorCode::VerificationWaitTimeout
        }
        "authentication cancelled" => ErrorCode::AuthenticationCancelled,
        "the shell has no process to inspect" => ErrorCode::ShellNoProcess,
        "reading a shell's working directory is not supported on Windows yet" => {
            ErrorCode::CwdUnsupportedWindows
        }
        "ftp session is missing a host" => ErrorCode::FtpMissingHost,
        "session closed" => ErrorCode::SessionClosed,
        "refusing to delete the remote root" => ErrorCode::RefuseDeleteRemoteRoot,
        "FTP folder is too large to report transfer progress" => ErrorCode::FtpProgressTooLarge,
        "only regular files can be uploaded" => ErrorCode::OnlyRegularFilesUpload,
        "session closed before the request completed" => ErrorCode::SessionClosedBeforeRequest,
        "serial session is missing a port name" => ErrorCode::SerialMissingPort,
        "cannot locate ~/.ssh/known_hosts: no home directory" => ErrorCode::KnownHostsNoHome,
        "that session is connected to a different server" => ErrorCode::SessionDifferentServer,
        "the connection this session would share has gone down" => {
            ErrorCode::SharedConnectionDown
        }
        "connection attempt cancelled" => ErrorCode::ConnectionAttemptCancelled,
        "the SSH server stopped responding" => ErrorCode::SshServerStoppedResponding,
        "session is missing a host" => ErrorCode::SshMissingHost,
        "session is missing a username" => ErrorCode::SshMissingUsername,
        "session opening cancelled" => ErrorCode::SessionOpeningCancelled,
        "the SSH server did not answer authentication in time" => ErrorCode::SshAuthTimeout,
        "public-key auth needs a private key path" => ErrorCode::PublicKeyNeedsPath,
        "the ssh agent holds no identities" => ErrorCode::AgentNoIdentities,
        "timed out writing to the SSH channel" => ErrorCode::SshChannelWriteTimeout,
        "the server did not accept an sftp channel" => ErrorCode::SftpChannelRejected,
        "the server does not offer the sftp subsystem" => ErrorCode::SftpSubsystemMissing,
        "remote folder is too large to report transfer progress" => {
            ErrorCode::RemoteProgressTooLarge
        }
        "telnet session is missing a host" => ErrorCode::TelnetMissingHost,
        "local folder is too large to report transfer progress" => {
            ErrorCode::LocalProgressTooLarge
        }
        "transfer cancelled" => ErrorCode::TransferCancelled,
        "a transfer may only use a path chosen in the file dialog" => {
            ErrorCode::TransferAccessDenied
        }
        "a transfer may only use a file or folder chosen in the file dialog" => {
            ErrorCode::TransferMustBeFileOrFolder
        }
        "refusing to transfer through a local symbolic link" => ErrorCode::TransferRefuseSymlink,
        "the jump host chain loops back on itself" => ErrorCode::JumpChainLoop,
        "the jump host session no longer exists" => ErrorCode::JumpHostSessionMissing,
        "the session no longer exists" => ErrorCode::SessionNoLongerExists,
        "group name cannot be empty" => ErrorCode::GroupNameEmpty,
        "a group cannot change its session kind" => ErrorCode::GroupKindChange,
        "a group cannot contain itself" => ErrorCode::GroupContainsItself,
        "parent group does not exist" => ErrorCode::ParentGroupMissing,
        "a group can only be nested under a group of the same session kind" => {
            ErrorCode::GroupKindMismatch
        }
        "a group cannot be moved into one of its own subgroups" => ErrorCode::GroupMoveIntoSelf,
        "config directory has no parent" => ErrorCode::ConfigDirNoParent,
        "random number generator unavailable" => ErrorCode::RandomUnavailable,
        "invalid vault key" => ErrorCode::InvalidVaultKey,
        "failed to encrypt credentials" => ErrorCode::EncryptCredentialsFailed,
        "credentials.json was written by a newer EdgeTerm (unknown cipher)" => {
            ErrorCode::CredentialsNewerCipher
        }
        "credentials.json is corrupt: bad nonce" => ErrorCode::CredentialsBadNonce,
        "credentials.json cannot be opened on this machine or account" => {
            ErrorCode::CredentialsCannotOpen
        }
        "credentials.json is corrupt" => ErrorCode::CredentialsCorrupt,
        "the store writer stopped" => ErrorCode::StoreWriterStopped,
        "unknown connection error" => ErrorCode::UnknownConnectionError,
        "the device's host key uses a non-standard `mpint` encoding (RFC 4251) — tick \"Legacy device compatibility\" on the session's SSH settings" => {
            ErrorCode::HandshakePaddedKey
        }
        "; the device speaks only algorithms behind the legacy opt-in — tick \"Legacy device compatibility\" on the session's SSH settings" => {
            ErrorCode::HandshakeLegacyHint
        }
        _ => return None,
    })
}

fn dynamic_code(message: &str) -> Option<(ErrorCode, Vec<String>)> {
    let values = |items: &[&str]| -> Vec<String> { items.iter().map(|v| v.to_string()).collect() };

    // Data file and app-layer messages with a specific prefix must come first.
    if let Some(rest) = message.strip_prefix("not an EdgeTerm data file: expected a .")
        && let Some(extension) = rest.strip_suffix(" file")
    {
        return Some((ErrorCode::ExpectedDataFileExtension, values(&[extension])));
    }
    if let Some(error) = message.strip_prefix("not an EdgeTerm data file: ") {
        return Some((ErrorCode::NotEdgeTermDataFileDetail, values(&[error])));
    }
    if let Some(id) = message
        .strip_prefix("connection for ")
        .and_then(|rest| rest.strip_suffix(" was closed"))
    {
        return Some((ErrorCode::ConnectionClosed, values(&[id])));
    }
    if let Some(error) = message.strip_prefix("ftp connection task failed: ") {
        return Some((ErrorCode::FtpConnectionTaskFailed, values(&[error])));
    }
    if let Some(id) = message
        .strip_prefix("serial session ")
        .and_then(|rest| rest.strip_suffix(" panicked while closing"))
    {
        return Some((ErrorCode::SerialClosePanicked, values(&[id])));
    }
    if let Some(error) = message.strip_prefix("cannot read image: ") {
        return Some((ErrorCode::CannotReadImage, values(&[error])));
    }
    if let Some(error) = message.strip_prefix("cannot create image directory: ") {
        return Some((ErrorCode::CannotCreateImageDirectory, values(&[error])));
    }
    if let Some(error) = message.strip_prefix("cannot copy image: ") {
        return Some((ErrorCode::CannotCopyImage, values(&[error])));
    }
    if let Some(error) = message.strip_prefix("cannot remove image: ") {
        return Some((ErrorCode::CannotRemoveImage, values(&[error])));
    }
    if let Some(size) = message
        .strip_prefix("EdgeTerm data file is larger than ")
        .and_then(|rest| rest.strip_suffix(" MiB"))
    {
        return Some((ErrorCode::DataFileTooLargeLimit, values(&[size])));
    }
    if let Some(path) = message.strip_suffix(" has no name to copy under") {
        return Some((ErrorCode::SourceHasNoName, values(&[path])));
    }
    if let Some(path) = message
        .strip_prefix("cannot copy ")
        .and_then(|rest| rest.strip_suffix(" into itself"))
    {
        return Some((ErrorCode::CopyIntoItself, values(&[path])));
    }
    if let Some(path) = message.strip_suffix(" is neither a file nor a folder") {
        return Some((ErrorCode::NotFileOrFolder, values(&[path])));
    }
    if let Some(path) = message.strip_suffix(" is not a folder") {
        return Some((ErrorCode::NotAFolder, values(&[path])));
    }
    if let Some(path) = message.strip_suffix(" names no folder") {
        return Some((ErrorCode::PathNamesNoFolder, values(&[path])));
    }
    if let Some(rest) = message
        .strip_prefix("the shown folder ")
        .and_then(|rest| rest.strip_suffix("; open it again before continuing"))
        && let Some((path, real)) = rest.split_once(" changed identity (now ")
        && let Some(real) = real.strip_suffix(')')
    {
        return Some((ErrorCode::ShownFolderChanged, values(&[path, real])));
    }
    if let Some(rest) = message.strip_prefix("cannot verify the shown folder ")
        && let Some((path, error)) = rest.split_once(": ")
    {
        return Some((ErrorCode::CannotVerifyShownFolder, values(&[path, error])));
    }
    if let Some(path) = message
        .strip_prefix("the Filer has not shown ")
        .and_then(|rest| rest.strip_suffix("; open it first"))
    {
        return Some((ErrorCode::FilerNotShown, values(&[path])));
    }
    if let Some(path) = message.strip_suffix(" is not an absolute path") {
        return Some((ErrorCode::PathNotAbsolute, values(&[path])));
    }
    if let Some(path) = message.strip_suffix(" must not contain '..'") {
        return Some((ErrorCode::PathContainsParent, values(&[path])));
    }
    if let Some(rest) = message.strip_prefix("cannot read the working directory of process ")
        && let Some((pid, error)) = rest.split_once(": ")
    {
        return Some((ErrorCode::CwdReadFailed, values(&[pid, error])));
    }
    if let Some(pid) = message
        .strip_prefix("reading the working directory of process ")
        .and_then(|rest| rest.strip_suffix(" is not supported on this platform"))
    {
        return Some((ErrorCode::CwdUnsupportedPlatform, values(&[pid])));
    }
    if let Some(reason) = message
        .strip_suffix("; a shell that reports its directory with OSC 7 is answered everywhere")
    {
        let with_detail = |code: ErrorCode, base: &str| -> Option<(ErrorCode, Vec<String>)> {
            let detail = &reason[base.len()..];
            if detail.is_empty() || (detail.starts_with(" (") && detail.ends_with(')')) {
                Some((code, values(&[detail])))
            } else {
                None
            }
        };
        let no_shell = "no shell of this connection was found on the server";
        if reason.starts_with(no_shell)
            && let Some(found) = with_detail(ErrorCode::CwdNoShellFound, no_shell)
        {
            return Some(found);
        }
        let no_connection =
            "the server did not set SSH_CONNECTION, so the shell cannot be located";
        if reason.starts_with(no_connection)
            && let Some(found) = with_detail(ErrorCode::CwdNoSshConnection, no_connection)
        {
            return Some(found);
        }
        let uninspectable = "the foreground process cannot be inspected (running as another user via sudo / su?)";
        if reason.starts_with(uninspectable)
            && let Some(found) =
                with_detail(ErrorCode::CwdForegroundUninspectable, uninspectable)
        {
            return Some(found);
        }
        let no_answer = "the server sent no answer";
        if reason.starts_with(no_answer)
            && let Some(found) = with_detail(ErrorCode::CwdNoAnswer, no_answer)
        {
            return Some(found);
        }
        if let Some(status_and_detail) = reason.strip_prefix("the directory query exited with status ")
        {
            let digits = status_and_detail
                .find(|ch: char| !ch.is_ascii_digit())
                .unwrap_or(status_and_detail.len());
            let status = &status_and_detail[..digits];
            let detail = &status_and_detail[digits..];
            if !status.is_empty()
                && (detail.is_empty() || (detail.starts_with(" (") && detail.ends_with(')')))
            {
                return Some((ErrorCode::CwdQueryExitStatus, values(&[status, detail])));
            }
        }
        return Some((ErrorCode::CwdQueryFailed, values(&[reason])));
    }

    // FTP.
    if let Some(error) = message.strip_prefix("ftp server did not send a welcome response: ") {
        return Some((ErrorCode::FtpNoWelcome, values(&[error])));
    }
    if let Some(rest) = message.strip_prefix("ftp authentication failed for ")
        && let Some((username, error)) = rest.split_once(": ")
    {
        return Some((ErrorCode::FtpAuthFailed, values(&[username, error])));
    }
    if let Some(error) = message.strip_prefix("ftp server refused binary transfer mode: ") {
        return Some((ErrorCode::FtpBinaryRefused, values(&[error])));
    }
    if let Some(error) = message.strip_prefix("ftp server did not report a working directory: ") {
        return Some((ErrorCode::FtpNoWorkingDir, values(&[error])));
    }
    if let Some(host) = message
        .strip_prefix("ftp host ")
        .and_then(|rest| rest.strip_suffix(" did not resolve to an address"))
    {
        return Some((ErrorCode::FtpHostUnresolved, values(&[host])));
    }
    if let Some(rest) = message.strip_prefix("cannot connect to ftp server ")
        && let Some((address, error)) = rest.split_once(": ")
        && let Some((host, port)) = address.rsplit_once(':')
    {
        return Some((ErrorCode::FtpConnectFailed, values(&[host, port, error])));
    }
    if let Some(error) = message.strip_prefix("cannot ask the server for its working directory: ") {
        return Some((ErrorCode::FtpAskWorkingDirFailed, values(&[error])));
    }
    if let Some(rest) = message.strip_prefix("cannot return to ")
        && let Some((original, error)) = rest.split_once(" on the server: ")
    {
        return Some((ErrorCode::FtpReturnOriginalFailed, values(&[original, error])));
    }
    if let Some(rest) = message.strip_prefix("cannot create remote folder ")
        && let Some((path, error)) = rest.split_once(": ")
    {
        return Some((ErrorCode::CreateRemoteFolderFailed, values(&[path, error])));
    }
    if let Some(path) = message.strip_prefix("remote path is a folder, not a file: ") {
        return Some((ErrorCode::RemotePathIsFolderNotFile, values(&[path])));
    }
    if let Some(response) = message.strip_prefix("cannot move the previous remote file aside: ") {
        return Some((ErrorCode::MoveRemoteFileAsideFailed, values(&[response])));
    }
    if let Some(rest) = message.strip_prefix("cannot replace ")
        && let Some((remote, rest)) = rest.split_once(": ")
        && let Some((error, rest)) =
            rest.split_once("; restoring the previous file also failed: ")
        && let Some((restore, backup)) = rest.split_once("; the old file remains at ")
    {
        return Some((
            ErrorCode::ReplaceRemoteFileFailed,
            values(&[remote, error, restore, backup]),
        ));
    }
    if let Some(rest) = message.strip_prefix("cannot commit the uploaded file to ")
        && let Some((remote, error)) = rest.split_once(": ")
    {
        return Some((ErrorCode::CommitUploadedFileFailed, values(&[remote, error])));
    }

    // Session layer.
    if let Some(bytes) = message
        .strip_prefix("refusing to queue ")
        .and_then(|rest| rest.strip_suffix(" bytes of input at once"))
    {
        return Some((ErrorCode::InputQueueTooLarge, values(&[bytes])));
    }
    if let Some(id) = message
        .strip_prefix("session ")
        .and_then(|rest| rest.strip_suffix(" is not open"))
    {
        return Some((ErrorCode::SessionNotOpen, values(&[id])));
    }
    if let Some(id) = message
        .strip_prefix("session ")
        .and_then(|rest| rest.strip_suffix(" is busy; the command was not queued"))
    {
        return Some((ErrorCode::SessionBusy, values(&[id])));
    }
    if let Some(id) = message
        .strip_prefix("session ")
        .and_then(|rest| rest.strip_suffix(" has terminated"))
    {
        return Some((ErrorCode::SessionTerminated, values(&[id])));
    }
    if let Some(id) = message
        .strip_prefix("session ")
        .and_then(|rest| rest.strip_suffix(" closed before writing binary data"))
    {
        return Some((ErrorCode::SessionClosedBeforeBinary, values(&[id])));
    }
    if let Some(kind) = message
        .strip_suffix(" sessions have no remote filesystem")
    {
        return Some((ErrorCode::NoRemoteFilesystem, values(&[kind])));
    }
    if let Some(kind) = message
        .strip_suffix(" sessions have no shell working directory")
    {
        return Some((ErrorCode::NoShellCwd, values(&[kind])));
    }
    if let Some(kind) = message
        .strip_suffix(" session does not accept binary terminal data")
    {
        return Some((ErrorCode::NoBinaryTerminalData, values(&[kind])));
    }
    if let Some(rest) = message.strip_prefix("cannot create the recording folder ")
        && let Some((path, error)) = rest.split_once(": ")
    {
        return Some((ErrorCode::CreateRecordingFolderFailed, values(&[path, error])));
    }
    if let Some(error) = message.strip_prefix("cannot start the recording thread: ") {
        return Some((ErrorCode::StartRecordingThreadFailed, values(&[error])));
    }
    if let Some(rest) = message.strip_prefix("cannot create the recording ")
        && let Some((path, error)) = rest.split_once(": ")
    {
        return Some((ErrorCode::CreateRecordingFailed, values(&[path, error])));
    }
    if let Some(rest) = message.strip_prefix("cannot create a recording in ")
        && let Some(path) = rest.strip_suffix(": too many files of the same second")
    {
        return Some((ErrorCode::RecordingNameExhausted, values(&[path])));
    }
    if let Some(rest) = message.strip_prefix("cannot open ")
        && let Some((port, error)) = rest.split_once(": ")
    {
        return Some((ErrorCode::SerialOpenFailed, values(&[port, error])));
    }

    // SSH and SFTP.
    if let Some(rest) = message.strip_prefix("cannot update ")
        && let Some((path, error)) = rest.split_once(": ")
    {
        return Some((ErrorCode::CannotUpdatePath, values(&[path, error])));
    }
    if let Some(error) = message.strip_prefix("invalid host key: ") {
        return Some((ErrorCode::InvalidHostKey, values(&[error])));
    }
    if let Some(error) = message.strip_prefix("cannot encode host key: ") {
        return Some((ErrorCode::CannotEncodeHostKey, values(&[error])));
    }
    if let Some(rest) = message
        .strip_suffix("; the device stopped responding mid-negotiation")
        && let Some((address, tail)) =
            rest.split_once(" did not complete the SSH handshake within ")
    {
        if let Some((seconds, via)) = tail.split_once("s via ") {
            return Some((
                ErrorCode::HandshakeTimeoutVia,
                values(&[address, seconds, via]),
            ));
        }
        if let Some(seconds) = tail.strip_suffix('s') {
            return Some((ErrorCode::HandshakeTimeout, values(&[address, seconds])));
        }
    }
    if let Some(rest) = message.strip_prefix("jump host ")
        && let Some((via, rest)) = rest.split_once(" cannot reach ")
        && let Some((address, error)) = rest.split_once(": ")
    {
        return Some((ErrorCode::JumpHostUnreachable, values(&[via, address, error])));
    }
    if let Some(via) = message
        .strip_prefix("jump host ")
        .and_then(|rest| rest.strip_suffix(" did not answer the tunnel request in time"))
    {
        return Some((ErrorCode::JumpHostTunnelTimeout, values(&[via])));
    }
    if let Some(rest) = message.strip_prefix("cannot check the host key of ") {
        if let Some((before, detail)) = rest.split_once(": ") {
            if let Some((address, via)) = before.split_once(" via ") {
                return Some((
                    ErrorCode::HostKeyCheckFailedVia,
                    values(&[address, via, detail]),
                ));
            }
            return Some((
                ErrorCode::HostKeyCheckFailed,
                values(&[before, detail]),
            ));
        }
    }
    if let Some(rest) = message.strip_prefix("cannot reach the ssh agent: ") {
        return Some((ErrorCode::AgentUnreachable, values(&[rest])));
    }
    if let Some(rest) =
        message.strip_prefix("cannot reach a Windows SSH agent (OpenSSH: ")
        && let Some(rest) = rest.strip_suffix(')')
        && let Some((named_pipe, pageant)) = rest.split_once("; Pageant: ")
    {
        return Some((
            ErrorCode::WindowsAgentUnreachable,
            values(&[named_pipe, pageant]),
        ));
    }
    if let Some(rest) = message.strip_prefix("cannot reach ") {
        if let Some((before, reason)) = rest.split_once(": ") {
            if let Some((address, via)) = before.split_once(" via ") {
                return Some((ErrorCode::SshUnreachableVia, values(&[address, via, reason])));
            }
            return Some((ErrorCode::SshUnreachable, values(&[before, reason])));
        }
    }
    if let Some(error) = message.strip_prefix("the server refused another channel on this connection (sshd limits them with MaxSessions, 10 by default): ") {
        return Some((ErrorCode::SshChannelLimitRefused, values(&[error])));
    }
    if let Some(error) = message.strip_prefix("the server did not accept a session channel: ") {
        return Some((ErrorCode::SshSessionChannelRejected, values(&[error])));
    }
    if let Some(request) = message
        .strip_prefix("the SSH server refused the ")
        .and_then(|rest| rest.strip_suffix(" request"))
    {
        return Some((ErrorCode::SshRequestRefused, values(&[request])));
    }
    if let Some(request) = message
        .strip_prefix("the SSH channel closed before answering the ")
        .and_then(|rest| rest.strip_suffix(" request"))
    {
        return Some((ErrorCode::SshChannelClosedBeforeAnswer, values(&[request])));
    }
    if let Some(request) = message
        .strip_prefix("the server did not answer the ")
        .and_then(|rest| rest.strip_suffix(" request in time"))
    {
        return Some((ErrorCode::SshRequestTimedOut, values(&[request])));
    }
    if let Some(rest) = message.strip_prefix("cannot load ")
        && let Some((path, error)) = rest.split_once(": ")
    {
        return Some((ErrorCode::CannotLoadPath, values(&[path, error])));
    }
    if let Some(username) = message
        .strip_prefix("authentication for ")
        .and_then(|rest| rest.strip_suffix(" was cancelled"))
    {
        return Some((ErrorCode::AuthCancelledForUser, values(&[username])));
    }
    if let Some(rest) = message.strip_prefix("the ")
        && let Some((method, rest)) = rest.split_once(" was accepted for ")
        && let Some((username, remaining)) = rest.split_once(
            ", but the server requires another authentication factor and offers only: ",
        )
    {
        return Some((
            ErrorCode::AnotherAuthFactorRequired,
            values(&[method, username, remaining]),
        ));
    }
    if let Some(username) = message.strip_prefix("no identity in the ssh agent was accepted for ") {
        return Some((ErrorCode::AgentIdentityRejected, values(&[username])));
    }
    if let Some(rest) = message
        .strip_prefix("authentication failed for ")
        && let Some(rest) = rest.strip_suffix(')')
        && let Some((username, method)) = rest.split_once(" (")
    {
        return Some((ErrorCode::AuthenticationFailed, values(&[username, method])));
    }
    if let Some(username) = message.strip_prefix("the server rejected the verification response for ") {
        return Some((ErrorCode::VerificationResponseRejected, values(&[username])));
    }
    if let Some(rest) = message.strip_prefix("the server asked ")
        && let Some((username, rest)) = rest.split_once(" for more than ")
        && let Some(rounds) = rest.strip_suffix(" rounds of verification")
    {
        return Some((ErrorCode::TooManyAuthRounds, values(&[username, rounds])));
    }
    if let Some(error) = message.strip_prefix("the ssh agent has no usable identities: ") {
        return Some((ErrorCode::AgentNoUsableIdentities, values(&[error])));
    }
    if let Some(error) = message.strip_prefix("agent authentication failed: ") {
        return Some((ErrorCode::AgentAuthFailed, values(&[error])));
    }
    if let Some(seconds) = message
        .strip_prefix("the server did not answer the working-directory query within ")
        .and_then(|rest| rest.strip_suffix('s'))
    {
        return Some((ErrorCode::RemoteCwdTimeout, values(&[seconds])));
    }
    if let Some(error) = message.strip_prefix("the server refused the sftp subsystem: ") {
        return Some((ErrorCode::SftpSubsystemRefused, values(&[error])));
    }
    if let Some(error) = message.strip_prefix("local folder preparation failed: ") {
        return Some((ErrorCode::LocalFolderPreparationFailed, values(&[error])));
    }
    if let Some(rest) = message.strip_prefix("remote file changed during download: expected ")
        && let Some((expected, rest)) = rest.split_once(" bytes, received ")
        && let Some((received, rest)) = rest.split_once(';')
        && rest.trim() == "the previous local file was kept"
    {
        return Some((
            ErrorCode::DownloadSizeMismatch,
            values(&[expected, received]),
        ));
    }
    if let Some(error) = message.strip_prefix("local file commit failed: ") {
        return Some((ErrorCode::LocalFileCommitFailed, values(&[error])));
    }
    if let Some(error) = message.strip_prefix("local folder scan failed: ") {
        return Some((ErrorCode::LocalFolderScanFailed, values(&[error])));
    }
    if let Some(path) = message.strip_prefix("remote path is not a folder: ") {
        return Some((ErrorCode::RemotePathNotFolder, values(&[path])));
    }
    if let Some(rest) = message
        .strip_prefix("remote commit task stopped; inspect ")
        && let Some((backup, remote)) = rest.split_once(" before retrying ")
    {
        return Some((ErrorCode::RemoteCommitTaskStopped, values(&[backup, remote])));
    }
    if let Some(rest) = message.strip_prefix("cannot read ") {
        if let Some((path, error)) = rest.split_once(": ") {
            return Some((ErrorCode::CannotReadPath, values(&[path, error])));
        }
    }

    // Telnet.
    if let Some(rest) = message
        .strip_prefix("connecting to ")
        .and_then(|rest| rest.strip_suffix(" timed out"))
        && let Some((host, port)) = rest.rsplit_once(':')
    {
        return Some((ErrorCode::TelnetConnectTimeout, values(&[host, port])));
    }
    if let Some(rest) = message.strip_prefix("cannot connect to ")
        && let Some((address, error)) = rest.split_once(": ")
        && let Some((host, port)) = address.rsplit_once(':')
    {
        return Some((ErrorCode::TelnetConnectFailed, values(&[host, port, error])));
    }

    // Transfer layer.
    if let Some(name) = message.strip_prefix("remote item has an unsafe local filename: ") {
        return Some((ErrorCode::UnsafeRemoteLocalName, values(&[name])));
    }
    if let Some(path) = message.strip_prefix("refusing to download through local symlink: ") {
        return Some((ErrorCode::RefuseDownloadSymlink, values(&[path])));
    }
    if let Some(path) = message.strip_prefix("local path is not a folder: ") {
        return Some((ErrorCode::LocalPathNotFolder, values(&[path])));
    }
    if let Some(path) = message.strip_prefix("refusing to replace local symlink: ") {
        return Some((ErrorCode::RefuseReplaceLocalSymlink, values(&[path])));
    }
    if let Some(path) = message.strip_prefix("local path is not a regular file: ") {
        return Some((ErrorCode::LocalPathNotRegularFile, values(&[path])));
    }
    if let Some(path) = message.strip_prefix("transfer target has no parent folder: ") {
        return Some((ErrorCode::TransferTargetNoParent, values(&[path])));
    }
    if let Some(path) = message.strip_prefix("invalid transfer target: ") {
        return Some((ErrorCode::InvalidTransferTarget, values(&[path])));
    }
    if let Some(path) = message.strip_prefix("remote target has no parent directory: ") {
        return Some((ErrorCode::RemoteTargetNoParent, values(&[path])));
    }
    if let Some(path) = message.strip_prefix("invalid remote target: ") {
        return Some((ErrorCode::InvalidRemoteTarget, values(&[path])));
    }
    if let Some(path) = message.strip_prefix("local file name is not valid Unicode: ") {
        return Some((ErrorCode::LocalNameNotUnicode, values(&[path])));
    }
    if let Some(name) = message.strip_prefix("local file name cannot be sent to the server: ") {
        return Some((ErrorCode::LocalNameNotSendable, values(&[name])));
    }
    if let Some(error) = message.strip_prefix("a transfer may only use a path chosen in the file dialog: ") {
        return Some((ErrorCode::TransferAccessDetail, values(&[error])));
    }
    if let Some(path) = message.strip_prefix("not a regular file: ") {
        return Some((ErrorCode::NotRegularFile, values(&[path])));
    }
    if let Some(path) = message.strip_prefix("file has no usable name: ") {
        return Some((ErrorCode::FileNoUsableName, values(&[path])));
    }
    if let Some(rest) = message
        .strip_prefix("ZMODEM read length must be between 1 and ")
        && let Some(size) = rest.strip_suffix(" bytes")
    {
        return Some((ErrorCode::ZmodemReadLengthInvalid, values(&[size])));
    }
    if let Some(path) = message.strip_prefix("refusing to write through the link at ") {
        return Some((ErrorCode::RefuseWriteThroughLink, values(&[path])));
    }
    if let Some(rest) = message
        .strip_prefix("ZMODEM write chunk exceeds ")
        && let Some(size) = rest.strip_suffix(" bytes")
    {
        return Some((ErrorCode::ZmodemWriteChunkTooLarge, values(&[size])));
    }

    // SSH handshake and host-key details embedded in outer errors.
    if let Some(rest) = message.strip_prefix("no ")
        && let Some((what, tail)) =
            rest.split_once(" in common with the server, which offers only: ")
    {
        let hint = "; the device speaks only algorithms behind the legacy opt-in — tick \"Legacy device compatibility\" on the session's SSH settings";
        let (offered, hint) = match tail.strip_suffix(hint) {
            Some(offered) => (offered, hint),
            None => (tail, ""),
        };
        let code = match what {
            "key exchange method" => ErrorCode::HandshakeNoCommonKex,
            "host key algorithm" => ErrorCode::HandshakeNoCommonKey,
            "cipher" => ErrorCode::HandshakeNoCommonCipher,
            "MAC" => ErrorCode::HandshakeNoCommonMac,
            "compression method" => ErrorCode::HandshakeNoCommonCompression,
            _ => ErrorCode::External,
        };
        if code != ErrorCode::External {
            return Some((code, values(&[offered, hint])));
        }
    }
    if let Some(rest) = message.strip_prefix("the key presented by ")
        && let Some((address, path)) = rest.split_once(" is revoked in ")
    {
        return Some((ErrorCode::HostKeyRevoked, values(&[address, path])));
    }
    if let Some(address) = message
        .strip_prefix("the host certificate for ")
        .and_then(|rest| {
            rest.strip_suffix(" has critical options EdgeTerm does not enforce")
        })
    {
        return Some((ErrorCode::HostCertCriticalOptions, values(&[address])));
    }
    if let Some((path, rest)) = message.split_once(" has a certificate-authority entry for ")
        && let Some((address, _)) = rest.split_once(
            ", but the presented certificate was not valid for this host",
        )
    {
        return Some((
            ErrorCode::HostCertAuthorityMismatch,
            values(&[path, address]),
        ));
    }
    if let Some((path, error)) = message.split_once(" cannot be read or parsed: ") {
        return Some((ErrorCode::KnownHostReadParse, values(&[path, error])));
    }
    if let Some((path, error)) = message.split_once(" cannot be written: ") {
        return Some((ErrorCode::KnownHostUnwritable, values(&[path, error])));
    }
    if let Some(rest) = message.strip_prefix("line ")
        && let Some((line, rest)) = rest.split_once(" for ")
    {
        if let Some(host) = rest.strip_suffix(" is incomplete; fix or remove it") {
            return Some((ErrorCode::KnownHostIncomplete, values(&[line, host])));
        }
        if let Some((host, error)) = rest.split_once(" has an invalid key: ") {
            return Some((ErrorCode::KnownHostInvalidKey, values(&[line, host, error])));
        }
    }
    if let Some(rest) = message.strip_prefix("line ")
        && let Some((line, error)) = rest.split_once(" uses an unsupported known_hosts marker")
        && error.is_empty()
    {
        return Some((ErrorCode::KnownHostUnsupportedMarker, values(&[line])));
    }
    if let Some(rest) = message.strip_prefix("line ")
        && let Some((line, error)) = rest.split_once(": ")
    {
        return Some((ErrorCode::KnownHostLineIo, values(&[line, error])));
    }
    if let Some(path) = message.strip_suffix(" is not a directory") {
        return Some((ErrorCode::KnownHostPathNotDirectory, values(&[path])));
    }

    // Store and configuration layer.
    if let Some(hops) = message
        .strip_prefix("the jump host chain is longer than ")
        .and_then(|rest| rest.strip_suffix(" hops"))
    {
        return Some((ErrorCode::JumpChainTooLong, values(&[hops])));
    }
    if let Some(name) = message
        .strip_prefix("the jump host session \"")
        .and_then(|rest| rest.strip_suffix("\" is not an SSH session"))
    {
        return Some((ErrorCode::JumpHostNotSsh, values(&[name])));
    }
    if let Some(limit) = message.strip_prefix("saved command limit is ") {
        return Some((ErrorCode::SavedCommandLimit, values(&[limit])));
    }
    if let Some(rest) = message
        .strip_prefix("this data file was written by a newer EdgeTerm (format ")
        && let Some(rest) = rest.strip_suffix(')')
        && let Some((found, supported)) = rest.split_once(" > ")
    {
        return Some((
            ErrorCode::DataFileFromNewerVersion,
            values(&[found, supported]),
        ));
    }
    if let Some(field) = message.strip_prefix("credentials.json is corrupt: bad ") {
        return Some((ErrorCode::CredentialsBadField, values(&[field])));
    }
    if let Some(path) = message.strip_suffix(
        " needs manual recovery before EdgeTerm can save; move or repair the unreadable file first",
    ) {
        return Some((ErrorCode::ManualRecoveryNeeded, values(&[path])));
    }

    None
}
