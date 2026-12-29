use std::borrow::Cow;
use std::fs::OpenOptions;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use parking_lot::Mutex;
use ring::hmac;
use russh::client::{
    self, AuthResult, DisconnectReason, GexParams, Handle, KeyboardInteractiveAuthResponse, Msg,
    Prompt,
};
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{parse_public_key_base64, Algorithm, HashAlg, PrivateKeyWithHashAlg, PublicKey};
use russh::{
    cipher, kex, mac, AlgorithmKind, Channel, ChannelMsg, MethodKind, MethodSet, Preferred,
};
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use tauri::AppHandle;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc::UnboundedReceiver;

use super::auth::{AuthPrompter, Challenge};
use super::recording::Recorder;
use super::transfer::{
    ensure_local_directory, plan_local_upload, safe_local_child, validate_local_file_target,
    CancelFlag, ProgressReporter,
};
use super::{
    emit_state, join_remote, locale, remote_entry_name, sort_entries, OutputPump, SessionCommand,
    SftpRequest, SftpResponse, TransferProgress,
};
use crate::error::{AppError, Result};
use crate::model::{
    AuthKind, AuthPromptField, DirListing, FileEntry, FileProperties, HostKeyChange,
    SessionProfile, PERMISSION_MASK,
};

/// How long output may sit in the pump before it is flushed to the UI.
const FLUSH_INTERVAL: Duration = Duration::from_millis(8);
const TRANSFER_CHUNK_SIZE: usize = 1024 * 1024;
/// How often an SFTP-only session, which has no channel to read from, checks
/// that its transport is still alive so a dropped connection is reported.
const SFTP_HEALTH_INTERVAL: Duration = Duration::from_secs(5);
/// How long a server gets to accept or refuse the sftp subsystem; see
/// `ensure_sftp`. Servers answer at once, so this only bounds a stuck one.
const SFTP_SUBSYSTEM_TIMEOUT: Duration = Duration::from_secs(5);
/// Most keyboard-interactive rounds one authentication attempt will answer.
/// RFC 4256 puts no limit on them, and a server that keeps asking would
/// otherwise keep the connection — and the user — busy forever.
const MAX_AUTH_ROUNDS: usize = 16;
/// How many times the user is asked for a password the profile does not
/// hold, the way OpenSSH's `NumberOfPasswordPrompts` defaults to three.
const PASSWORD_ATTEMPTS: usize = 3;
/// Shown above the server's next question when the profile's password was
/// refused, so a password that was rotated elsewhere reads as the cause.
const SAVED_PASSWORD_REJECTED: &str = "The saved password was rejected.";

/// Key exchange methods, strongest first: russh's default list with the NIST
/// ECDH curves where OpenSSH's default list has them. russh leaves them out,
/// and plenty of network gear offers nothing newer — the H3C switch in issue
/// #60 lists `ecdh-sha2-nistp256` first.
const KEX_ORDER: &[kex::Name] = &[
    kex::MLKEM768X25519_SHA256,
    kex::CURVE25519,
    kex::CURVE25519_PRE_RFC_8731,
    kex::ECDH_SHA2_NISTP256,
    kex::ECDH_SHA2_NISTP384,
    kex::ECDH_SHA2_NISTP521,
    kex::DH_GEX_SHA256,
    kex::DH_G18_SHA512,
    kex::DH_G17_SHA512,
    kex::DH_G16_SHA512,
    kex::DH_G15_SHA512,
    kex::DH_G14_SHA256,
];

/// What a server offering nothing better is still connected with (issue
/// #60): switches, routers and firewalls keep SSH stacks that stop at SHA-1
/// key exchange hashes, CBC ciphers and SHA-1 MACs, and the terminal clients
/// network engineers use still talk to them. They come after every modern
/// choice and the client's order decides, so a server that supports anything
/// better gets that. Nobody in the middle can strip the better choices to
/// force these either: both sides' lists are part of the exchange hash the
/// host key signs.
///
/// group14-sha1 comes before group-exchange-sha1 because the size of an
/// exchanged group is only known once the method is settled: a device whose
/// moduli are smaller than `GEX_MIN_GROUP_BITS` fails the connection there,
/// with no way back to the fixed 2048-bit group it also offers.
const LEGACY_KEX: &[kex::Name] = &[kex::DH_G14_SHA1, kex::DH_GEX_SHA1, kex::DH_G1_SHA1];

/// Markers that ride in the key exchange list without being methods: RFC 8308
/// extension negotiation and OpenSSH's strict key exchange (the Terrapin fix).
const KEX_EXTENSIONS: &[kex::Name] = &[
    kex::EXTENSION_SUPPORT_AS_CLIENT,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
];

/// russh's default ciphers plus aes128-gcm, which OpenSSH offers too.
const CIPHER_ORDER: &[cipher::Name] = &[
    cipher::CHACHA20_POLY1305,
    cipher::AES_256_GCM,
    cipher::AES_128_GCM,
    cipher::AES_256_CTR,
    cipher::AES_192_CTR,
    cipher::AES_128_CTR,
];

/// See `LEGACY_KEX`. 3des-cbc would need russh's `des` feature.
const LEGACY_CIPHERS: &[cipher::Name] = &[
    cipher::AES_256_CBC,
    cipher::AES_192_CBC,
    cipher::AES_128_CBC,
];

const MAC_ORDER: &[mac::Name] = &[
    mac::HMAC_SHA512_ETM,
    mac::HMAC_SHA256_ETM,
    mac::HMAC_SHA512,
    mac::HMAC_SHA256,
];

/// See `LEGACY_KEX`.
const LEGACY_MACS: &[mac::Name] = &[mac::HMAC_SHA1_ETM, mac::HMAC_SHA1];

/// Smallest group a group exchange may hand the client. russh asks for 3072
/// bits by default, more than an old device's moduli reach; 2048 is OpenSSH's
/// floor, and the lowest russh accepts.
const GEX_MIN_GROUP_BITS: usize = 2048;

/// The transport settings every hop, jump host or target, connects with.
fn client_config() -> client::Config {
    let gex = GexParams::default();
    client::Config {
        inactivity_timeout: None,
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        nodelay: true,
        preferred: Preferred {
            kex: Cow::Owned([KEX_ORDER, LEGACY_KEX, KEX_EXTENSIONS].concat()),
            cipher: Cow::Owned([CIPHER_ORDER, LEGACY_CIPHERS].concat()),
            mac: Cow::Owned([MAC_ORDER, LEGACY_MACS].concat()),
            // Host keys: russh's list already ends in `ssh-rsa`.
            ..Preferred::DEFAULT
        },
        gex: GexParams::new(
            GEX_MIN_GROUP_BITS,
            gex.preferred_group_size(),
            gex.max_group_size(),
        )
        .expect("russh's own group sizes stay above the lowered floor"),
        ..Default::default()
    }
}

/// russh's report of a failed negotiation lists our algorithms before the
/// server's: a wall of names in which the part the user needs, what the
/// server offers, comes last.
fn handshake_failure(e: &russh::Error) -> String {
    let russh::Error::NoCommonAlgo { kind, theirs, .. } = e else {
        return e.to_string();
    };
    let what = match kind {
        AlgorithmKind::Kex => "key exchange method",
        AlgorithmKind::Key => "host key algorithm",
        AlgorithmKind::Cipher => "cipher",
        AlgorithmKind::Mac => "MAC",
        AlgorithmKind::Compression => "compression method",
    };
    let offered: Vec<&str> = theirs
        .iter()
        .map(String::as_str)
        // The server's key exchange list carries the markers too.
        .filter(|name| !name.starts_with("ext-info-") && !name.starts_with("kex-strict-"))
        .collect();
    format!(
        "no {what} in common with the server, which offers only: {}",
        offered.join(", ")
    )
}

/// Host key policy: trust on first use, refuse on change.
///
/// An unknown host is recorded in `~/.ssh/known_hosts` and accepted (OpenSSH's
/// `StrictHostKeyChecking=accept-new`). A host whose key no longer matches the
/// recorded one is refused outright.
struct Client {
    host: String,
    port: u16,
    /// The file the policy checks against. Every session leaves it unset and
    /// gets the user's own `~/.ssh/known_hosts`; tests point it at a scratch
    /// file so a handshake can be run without touching that one.
    known_hosts: Option<PathBuf>,
    /// Non-empty `SSH_MSG_DISCONNECT` description sent by the server so
    /// `connect_hop` can surface the device's reason instead of bare
    /// "Disconnected".
    disconnect_message: Arc<Mutex<Option<String>>>,
}

/// Why the handshake failed. Carrying the host key verdict out of the russh
/// handler lets `connect` report a refused key to the user instead of
/// surfacing russh's terse "Unknown server key".
#[derive(Debug)]
enum HandshakeError {
    Ssh(russh::Error),
    /// The server sent `SSH_MSG_DISCONNECT` with a human-readable reason
    /// before the handshake completed.
    RemoteDisconnect(String),
    /// `known_hosts` line `line` records a different key of the same
    /// algorithm for this host (and no matching line records the presented
    /// key), so the connection was refused.
    HostKeyChanged {
        known_hosts: PathBuf,
        line: usize,
        key: Box<PublicKey>,
    },
    /// `known_hosts` line `line` explicitly revokes the presented key
    /// (`@revoked`), so the connection must be refused outright.
    HostKeyRevoked {
        known_hosts: PathBuf,
        line: usize,
    },
}

impl From<russh::Error> for HandshakeError {
    fn from(e: russh::Error) -> Self {
        HandshakeError::Ssh(e)
    }
}

impl client::Handler for Client {
    type Error = HandshakeError;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKey,
    ) -> std::result::Result<bool, Self::Error> {
        match self.known_hosts.clone().or_else(known_hosts_file) {
            Some(path) => {
                verify_host_key(&self.host, self.port, server_public_key, &path).map(|()| true)
            }
            // Without a home directory there is nothing to check against or
            // to record into.
            None => Ok(true),
        }
    }

    async fn disconnected(
        &mut self,
        reason: DisconnectReason<Self::Error>,
    ) -> std::result::Result<(), Self::Error> {
        match reason {
            DisconnectReason::ReceivedDisconnect(info) => {
                let message = info.message.trim();
                if message.is_empty() {
                    Ok(())
                } else {
                    let message = message.to_string();
                    *self.disconnect_message.lock() = Some(message.clone());
                    Err(HandshakeError::RemoteDisconnect(message))
                }
            }
            DisconnectReason::Error(e) => Err(e),
        }
    }
}

fn known_hosts_file() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".ssh").join("known_hosts"))
}

/// Canonical host token OpenSSH stores and matches in `known_hosts`:
/// `host` on port 22, `[host]:port` on any other port.
fn known_host_token(host: &str, port: u16) -> String {
    let trimmed = host.trim();
    let bare = trimmed
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(trimmed);
    if port == 22 {
        bare.to_string()
    } else {
        format!("[{bare}]:{port}")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KnownHostsMarker {
    Revoked,
    CertAuthority,
}

struct ParsedKnownHost<'a> {
    marker: Option<KnownHostsMarker>,
    hosts_field: &'a str,
    rest_after_hosts: &'a str,
    key: PublicKey,
}

fn split_ws_once(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start_matches([' ', '\t']);
    if s.is_empty() {
        return None;
    }
    match s.find([' ', '\t']) {
        Some(pos) => Some((&s[..pos], s[pos..].trim_start_matches([' ', '\t']))),
        None => Some((s, "")),
    }
}

/// Parses one `known_hosts` line per `sshd(8)`: optional `@marker`, host
/// pattern list (or `|1|salt|hash`), key type, base64 key, and optional
/// comment. Blank lines, `#` comments, unknown markers, and legacy/unsupported
/// key types (such as SSHv1 numeric RSA or `ssh-dss`) yield `None` so one
/// unrelated line never aborts scanning the rest of the file.
fn parse_known_host_line(raw_line: &str) -> Option<ParsedKnownHost<'_>> {
    let line = raw_line
        .trim_end_matches(['\r', '\n'])
        .trim_matches([' ', '\t']);
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (marker, after_marker) = if line.starts_with('@') {
        let (raw_marker, rest) = split_ws_once(line)?;
        let marker = match raw_marker {
            "@revoked" => KnownHostsMarker::Revoked,
            "@cert-authority" => KnownHostsMarker::CertAuthority,
            _ => return None,
        };
        (Some(marker), rest)
    } else {
        (None, line)
    };
    let (hosts_field, rest_after_hosts) = split_ws_once(after_marker)?;
    let (key_type, after_type) = split_ws_once(rest_after_hosts)?;
    let (key_base64, _) = split_ws_once(after_type)?;
    let key = parse_public_key_base64(key_base64).ok()?;
    if key.algorithm().as_str() != key_type {
        return None;
    }
    Some(ParsedKnownHost {
        marker,
        hosts_field,
        rest_after_hosts,
        key,
    })
}

/// Iterative glob match supporting `*` and `?` over already case-folded chars.
fn glob_chars(pattern: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star_p = None;
    let mut star_t = 0;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star_p = Some(p);
            p += 1;
            star_t = t;
        } else if let Some(sp) = star_p {
            p = sp + 1;
            star_t += 1;
            t = star_t;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

/// Matches `host_token` against an OpenSSH `known_hosts` host field: either a
/// single `|1|salt|hash` HMAC-SHA1 entry or a comma-separated pattern list
/// supporting `*`, `?`, and `!` negations (case-insensitive).
fn known_host_matches(host_token: &str, hosts_field: &str) -> bool {
    if let Some(rest) = hosts_field.strip_prefix("|1|") {
        let Some((salt_b64, hash_b64)) = rest.split_once('|') else {
            return false;
        };
        if hash_b64.contains(['|', ',']) {
            return false;
        }
        let (Ok(salt), Ok(expected)) = (B64.decode(salt_b64), B64.decode(hash_b64)) else {
            return false;
        };
        let mac_key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
        let lower = host_token.to_lowercase();
        return hmac::verify(&mac_key, lower.as_bytes(), &expected).is_ok()
            || (lower != host_token
                && hmac::verify(&mac_key, host_token.as_bytes(), &expected).is_ok());
    }

    let target: Vec<char> = host_token.to_lowercase().chars().collect();
    let mut matched = false;
    for raw_pattern in hosts_field.split(',') {
        if raw_pattern.is_empty() {
            continue;
        }
        if let Some(negated) = raw_pattern.strip_prefix('!') {
            if negated.starts_with("|1|") {
                continue;
            }
            let pat: Vec<char> = negated.to_lowercase().chars().collect();
            if glob_chars(&pat, &target) {
                return false;
            }
        } else {
            let pat: Vec<char> = raw_pattern.to_lowercase().chars().collect();
            if glob_chars(&pat, &target) {
                matched = true;
            }
        }
    }
    matched
}

fn same_host_key_family(a: &Algorithm, b: &Algorithm) -> bool {
    a == b || (a.clone().is_rsa() && b.clone().is_rsa())
}

enum KnownHostsVerdict {
    Matched,
    Unknown,
    Changed { line: usize },
    Revoked { line: usize },
}

/// Evaluates `key` against all entries in `content` using OpenSSH semantics
/// (issue #129): `@revoked` always wins, otherwise any matching host entry
/// whose key data equals `key` satisfies verification even when earlier or
/// later lines record other keys of the same algorithm (e.g. multiple backend
/// nodes behind a load-balanced VIP).
fn check_known_hosts_content(
    host: &str,
    port: u16,
    key: &PublicKey,
    content: &str,
) -> KnownHostsVerdict {
    let token = known_host_token(host, port);
    let mut matched = false;
    let mut first_conflict = None;

    for (index, raw_line) in content.lines().enumerate() {
        let Some(entry) = parse_known_host_line(raw_line) else {
            continue;
        };
        let line = index + 1;
        match entry.marker {
            Some(KnownHostsMarker::Revoked) => {
                if known_host_matches(&token, entry.hosts_field)
                    && entry.key.key_data() == key.key_data()
                {
                    return KnownHostsVerdict::Revoked { line };
                }
            }
            Some(KnownHostsMarker::CertAuthority) => continue,
            None => {
                if !known_host_matches(&token, entry.hosts_field) {
                    continue;
                }
                if entry.key.key_data() == key.key_data() {
                    matched = true;
                } else if same_host_key_family(&entry.key.algorithm(), &key.algorithm()) {
                    first_conflict.get_or_insert(line);
                }
            }
        }
    }

    if matched {
        KnownHostsVerdict::Matched
    } else if let Some(line) = first_conflict {
        KnownHostsVerdict::Changed { line }
    } else {
        KnownHostsVerdict::Unknown
    }
}

/// Appends `{host_token} {alg} {base64}\n` to `known_hosts`, creating parent
/// directories if needed and avoiding a leading blank line on a new file.
fn record_host_key(host: &str, port: u16, key: &PublicKey, known_hosts: &Path) -> Result<()> {
    if let Some(parent) = known_hosts.parent() {
        if !parent.exists() {
            std::fs::create_dir_all(parent)
                .map_err(|e| AppError::new(format!("cannot create {}: {e}", parent.display())))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
    }

    let mut options = OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(known_hosts)
        .map_err(|e| AppError::new(format!("cannot update {}: {e}", known_hosts.display())))?;

    let len = file
        .metadata()
        .map_err(|e| AppError::new(format!("cannot stat {}: {e}", known_hosts.display())))?
        .len();
    let mut needs_newline = false;
    if len > 0 {
        let mut last = [0_u8; 1];
        file.seek(SeekFrom::End(-1))
            .and_then(|_| file.read_exact(&mut last))
            .map_err(|e| AppError::new(format!("cannot read {}: {e}", known_hosts.display())))?;
        needs_newline = last[0] != b'\n';
        file.seek(SeekFrom::End(0))
            .map_err(|e| AppError::new(format!("cannot seek {}: {e}", known_hosts.display())))?;
    }

    let clean = PublicKey::from(key.key_data().clone());
    let encoded = clean
        .to_openssh()
        .map_err(|e| AppError::new(format!("cannot encode host key: {e}")))?;
    let token = known_host_token(host, port);
    if needs_newline {
        file.write_all(b"\n")
            .map_err(|e| AppError::new(format!("cannot update {}: {e}", known_hosts.display())))?;
    }
    writeln!(file, "{token} {encoded}")
        .and_then(|()| file.flush())
        .map_err(|e| AppError::new(format!("cannot update {}: {e}", known_hosts.display())))
}

/// Apply the accept-new policy against the entries in `known_hosts`.
fn verify_host_key(
    host: &str,
    port: u16,
    key: &PublicKey,
    known_hosts: &Path,
) -> std::result::Result<(), HandshakeError> {
    let verdict = match std::fs::read(known_hosts) {
        Ok(bytes) => check_known_hosts_content(host, port, key, &String::from_utf8_lossy(&bytes)),
        Err(_) => KnownHostsVerdict::Unknown,
    };
    match verdict {
        KnownHostsVerdict::Matched => Ok(()),
        KnownHostsVerdict::Changed { line } => Err(HandshakeError::HostKeyChanged {
            known_hosts: known_hosts.to_path_buf(),
            line,
            key: Box::new(key.clone()),
        }),
        KnownHostsVerdict::Revoked { line } => Err(HandshakeError::HostKeyRevoked {
            known_hosts: known_hosts.to_path_buf(),
            line,
        }),
        KnownHostsVerdict::Unknown => {
            let _ = record_host_key(host, port, key, known_hosts);
            Ok(())
        }
    }
}

/// Record `key` alongside any keys `known_hosts` already holds for `host:port`
/// (for example, another backend node behind a load-balanced VIP).
fn add_host_key(host: &str, port: u16, key: &PublicKey, known_hosts: &Path) -> Result<()> {
    if let Ok(bytes) = std::fs::read(known_hosts) {
        match check_known_hosts_content(host, port, key, &String::from_utf8_lossy(&bytes)) {
            KnownHostsVerdict::Revoked { line } => {
                return Err(AppError::new(format!(
                    "host key for {host}:{port} is marked @revoked in {} line {line}",
                    known_hosts.display()
                )));
            }
            KnownHostsVerdict::Matched => return Ok(()),
            KnownHostsVerdict::Changed { .. } | KnownHostsVerdict::Unknown => {}
        }
    }
    record_host_key(host, port, key, known_hosts)
}

/// Record `key` as the only key for `host:port`, dropping every plain entry
/// the file held for it while preserving comments, `@cert-authority` /
/// `@revoked` lines, and other hosts sharing a comma-separated or wildcard
/// line. Accepting a changed key as a replacement is `ssh-keygen -R` followed
/// by a fresh first contact.
fn replace_host_key(host: &str, port: u16, key: &PublicKey, known_hosts: &Path) -> Result<()> {
    let token = known_host_token(host, port);
    match std::fs::read(known_hosts) {
        Ok(bytes) => {
            let content = String::from_utf8_lossy(&bytes);
            if let KnownHostsVerdict::Revoked { line } =
                check_known_hosts_content(host, port, key, &content)
            {
                return Err(AppError::new(format!(
                    "host key for {host}:{port} is marked @revoked in {} line {line}",
                    known_hosts.display()
                )));
            }
            let mut changed = false;
            let mut kept = String::with_capacity(content.len());
            for raw_line in content.split_inclusive('\n') {
                let (body, ending) = if let Some(b) = raw_line.strip_suffix("\r\n") {
                    (b, "\r\n")
                } else if let Some(b) = raw_line.strip_suffix('\n') {
                    (b, "\n")
                } else {
                    (raw_line, "")
                };
                let Some(entry) = parse_known_host_line(body) else {
                    kept.push_str(raw_line);
                    continue;
                };
                if entry.marker.is_some() || !known_host_matches(&token, entry.hosts_field) {
                    kept.push_str(raw_line);
                    continue;
                }
                changed = true;
                if entry.hosts_field.starts_with("|1|") {
                    continue;
                }
                let kept_patterns: Vec<&str> = entry
                    .hosts_field
                    .split(',')
                    .filter(|p| !p.is_empty())
                    .filter(|p| {
                        p.starts_with('!')
                            || p.contains(['*', '?'])
                            || !known_host_matches(&token, p)
                    })
                    .collect();
                if !kept_patterns.iter().any(|p| !p.starts_with('!')) {
                    continue;
                }
                let mut new_hosts = kept_patterns.join(",");
                if known_host_matches(&token, &new_hosts) {
                    new_hosts.push_str(&format!(",!{}", token.to_lowercase()));
                }
                kept.push_str(&format!(
                    "{new_hosts} {}{ending}",
                    entry.rest_after_hosts.trim_end_matches([' ', '\t'])
                ));
            }
            if changed {
                std::fs::write(known_hosts, kept).map_err(|e| {
                    AppError::new(format!("cannot update {}: {e}", known_hosts.display()))
                })?;
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(AppError::new(format!(
                "cannot read {}: {e}",
                known_hosts.display()
            )));
        }
    }
    record_host_key(host, port, key, known_hosts)
}

/// Accept the key a host presented after it was refused as changed:
/// `public_key` is the OpenSSH public key line from the reported
/// `HostKeyChange`. When `replace` is true, existing entries for `host:port`
/// are removed first; when false, they are kept alongside the new key.
pub fn accept_host_key(host: &str, port: u16, public_key: &str, replace: bool) -> Result<()> {
    let key = PublicKey::from_openssh(public_key)
        .map_err(|e| AppError::new(format!("invalid host key: {e}")))?;
    let known_hosts = known_hosts_file()
        .ok_or_else(|| AppError::new("cannot locate ~/.ssh/known_hosts: no home directory"))?;
    if replace {
        replace_host_key(host, port, &key, &known_hosts)
    } else {
        add_host_key(host, port, &key, &known_hosts)
    }
}

/// Describe a refused host key for the frontend, which shows it to the user
/// and offers to accept the new key.
fn describe_host_key_change(
    host: &str,
    port: u16,
    known_hosts: &Path,
    line: usize,
    key: &PublicKey,
) -> Result<HostKeyChange> {
    let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
    let public_key = key
        .to_openssh()
        .map_err(|e| AppError::new(format!("cannot encode host key: {e}")))?;
    Ok(HostKeyChange {
        message: format!(
            "host key for {host}:{port} has changed: the server now presents {fingerprint}, \
             which does not match {} line {line}",
            known_hosts.display()
        ),
        host: host.to_string(),
        port,
        key_type: key.algorithm().to_string(),
        fingerprint,
        public_key,
        known_hosts: known_hosts.display().to_string(),
        line,
    })
}

/// One session's authenticated SSH transport and its jump-host connections.
/// The shell and Filer use channels of this transport; ending the session
/// disconnects it and then tears down the jump chain.
struct SessionTransport {
    handle: Arc<Handle<Client>>,
    /// Taken by `Drop`, which needs to own the hops to tear them down.
    hops: Option<Hops>,
}

impl Drop for SessionTransport {
    /// Ends the transport when its session closes. Disconnecting is
    /// asynchronous and dropping is not, so the goodbye is sent from a task;
    /// the handle and the hops are moved into it and released there.
    fn drop(&mut self) {
        let handle = self.handle.clone();
        let hops = self.hops.take();
        tauri::async_runtime::spawn(async move {
            let _ = handle
                .disconnect(russh::Disconnect::ByApplication, "", "en")
                .await;
            if let Some(hops) = hops {
                hops.disconnect().await;
            }
        });
    }
}

pub struct SshConnection {
    transport: SessionTransport,
    channel: Channel<Msg>,
}

/// The jump-host transports a session runs over, first hop first (empty for
/// a direct connection). Every later transport is an SSH session inside a
/// `direct-tcpip` channel of the previous one, and dropping a hop's handle
/// ends its russh session and with it everything tunnelled through it, so
/// the hops live exactly as long as the session they carry and are torn
/// down last hop first.
struct Hops(Vec<Handle<Client>>);

impl Hops {
    async fn disconnect(self) {
        for hop in self.0.into_iter().rev() {
            let _ = hop
                .disconnect(russh::Disconnect::ByApplication, "", "en")
                .await;
        }
    }
}

pub enum ConnectOutcome<T> {
    Ready(T),
    /// The handshake was refused because the host's key changed; nothing was
    /// opened. The user may accept the key and connect again.
    HostKeyChanged(HostKeyChange),
}

/// An SSH transport that carries only the SFTP subsystem: a file-transfer
/// session with no shell channel or PTY. See `spawn_sftp`.
pub struct SftpConnection {
    transport: SessionTransport,
}

/// An authenticated transport together with the jump-host transports it
/// runs over.
struct Transport {
    handle: Handle<Client>,
    hops: Hops,
}

/// Opens the transport and authenticates, applying the trust-on-first-use host
/// key policy. It stops short of requesting any channel, so both an interactive
/// shell and a bare SFTP subsystem can be layered on top of the same handshake.
///
/// `jumps` are the jump hosts to go through, first hop first (OpenSSH's
/// `ProxyJump`): each is connected in turn, the next one through a
/// `direct-tcpip` channel of the previous, and the profile's own handshake
/// runs through the last. A refused host key anywhere in the chain stops it
/// there and reports that host, so the user can accept it and try again.
async fn connect_handle(
    profile: &SessionProfile,
    jumps: &[SessionProfile],
    prompter: &AuthPrompter<'_>,
) -> Result<ConnectOutcome<Transport>> {
    let mut hops: Vec<Handle<Client>> = Vec::with_capacity(jumps.len());
    for (index, jump) in jumps.iter().enumerate() {
        let via = index.checked_sub(1).map(|previous| Via {
            handle: &hops[previous],
            label: jumps[previous].address(),
        });
        match connect_hop(jump, via.as_ref(), prompter).await? {
            ConnectOutcome::Ready(handle) => hops.push(handle),
            ConnectOutcome::HostKeyChanged(change) => {
                return Ok(ConnectOutcome::HostKeyChanged(change));
            }
        }
    }
    let via = jumps.last().map(|jump| Via {
        handle: hops.last().expect("one hop per jump host"),
        label: jump.address(),
    });
    match connect_hop(profile, via.as_ref(), prompter).await? {
        ConnectOutcome::Ready(handle) => Ok(ConnectOutcome::Ready(Transport {
            handle,
            hops: Hops(hops),
        })),
        ConnectOutcome::HostKeyChanged(change) => Ok(ConnectOutcome::HostKeyChanged(change)),
    }
}

/// The jump host a hop is opened through: the transport to tunnel over and
/// its `host:port` for error messages.
struct Via<'a> {
    handle: &'a Handle<Client>,
    label: String,
}

/// Opens one SSH transport and authenticates on it — directly, or inside a
/// `direct-tcpip` channel of `via` when the host sits behind a jump host.
/// The host-key policy and the credentials are the profile's own either way:
/// the handshake is end to end and the jump host only ever carries
/// ciphertext, so no key or password has to exist on it.
async fn connect_hop(
    profile: &SessionProfile,
    via: Option<&Via<'_>>,
    prompter: &AuthPrompter<'_>,
) -> Result<ConnectOutcome<Handle<Client>>> {
    let host = profile
        .host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(str::to_string)
        .ok_or_else(|| AppError::new("session is missing a host"))?;
    let port = profile.port.unwrap_or(22);

    let config = Arc::new(client_config());
    let disconnect_message = Arc::new(Mutex::new(None));
    let handler = Client {
        host: host.clone(),
        port,
        known_hosts: None,
        disconnect_message: disconnect_message.clone(),
    };

    let connected = match via {
        None => client::connect(config, (host.as_str(), port), handler).await,
        Some(via) => {
            // What OpenSSH's `-W host:port` asks the jump host for: a plain
            // TCP connection from it to the target, which then carries the
            // target's own SSH handshake.
            let tunnel = via
                .handle
                .channel_open_direct_tcpip(host.as_str(), u32::from(port), "127.0.0.1", 0)
                .await
                .map_err(|e| {
                    AppError::new(format!(
                        "jump host {} cannot reach {host}:{port}: {e}",
                        via.label
                    ))
                })?;
            client::connect_stream(config, tunnel.into_stream(), handler).await
        }
    };

    let mut handle = match map_handshake_outcome(
        &host,
        port,
        via.map(|v| v.label.as_str()),
        &disconnect_message,
        connected,
    )? {
        ConnectOutcome::Ready(handle) => handle,
        ConnectOutcome::HostKeyChanged(change) => {
            return Ok(ConnectOutcome::HostKeyChanged(change));
        }
    };

    let address = format!("{host}:{port}");
    let username = resolve_username(profile, &address, prompter).await?;
    if let Err(err) = authenticate(&mut handle, profile, &username, &address, prompter).await {
        if let Some(reason) = disconnect_message.lock().clone() {
            if !err.0.contains(&reason) {
                return Err(AppError::new(format!(
                    "{} (server disconnected: {reason})",
                    err.0
                )));
            }
        }
        return Err(err);
    }
    Ok(ConnectOutcome::Ready(handle))
}

fn map_handshake_outcome(
    host: &str,
    port: u16,
    via_label: Option<&str>,
    disconnect_message: &Mutex<Option<String>>,
    connected: std::result::Result<Handle<Client>, HandshakeError>,
) -> Result<ConnectOutcome<Handle<Client>>> {
    match connected {
        Ok(handle) => Ok(ConnectOutcome::Ready(handle)),
        Err(HandshakeError::HostKeyChanged {
            known_hosts,
            line,
            key,
        }) => Ok(ConnectOutcome::HostKeyChanged(describe_host_key_change(
            host,
            port,
            &known_hosts,
            line,
            &key,
        )?)),
        Err(HandshakeError::HostKeyRevoked { known_hosts, line }) => Err(AppError::new(format!(
            "host key for {host}:{port} is marked @revoked in {} line {line}",
            known_hosts.display()
        ))),
        Err(HandshakeError::RemoteDisconnect(reason)) => Err(AppError::new(match via_label {
            None => format!("cannot reach {host}:{port}: server disconnected: {reason}"),
            Some(label) => {
                format!("cannot reach {host}:{port} via {label}: server disconnected: {reason}")
            }
        })),
        Err(HandshakeError::Ssh(e)) => {
            let reason = disconnect_message
                .lock()
                .clone()
                .map(|msg| format!("server disconnected: {msg}"))
                .unwrap_or_else(|| handshake_failure(&e));
            Err(AppError::new(match via_label {
                None => format!("cannot reach {host}:{port}: {reason}"),
                Some(label) => format!("cannot reach {host}:{port} via {label}: {reason}"),
            }))
        }
    }
}

/// Returns the profile's username, or asks the user for one over the
/// authentication prompt channel when the profile holds none (issue #90).
/// Runs after the transport handshake and host-key check so an unreachable
/// host or a changed host key stops the connection before asking for a name.
async fn resolve_username(
    profile: &SessionProfile,
    address: &str,
    prompter: &AuthPrompter<'_>,
) -> Result<String> {
    if let Some(username) = profile
        .username
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        return Ok(username.to_string());
    }

    let mut note = "";
    loop {
        let challenge = Challenge {
            address: address.to_string(),
            username: String::new(),
            name: "Username Required".to_string(),
            instructions: note.to_string(),
            prompts: vec![AuthPromptField {
                prompt: "Username:".to_string(),
                echo: true,
            }],
        };
        let Some(answers) = prompter.ask(challenge).await? else {
            return Err(AppError::new(format!(
                "authentication for {address} was cancelled"
            )));
        };
        let username = answers
            .into_iter()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        if !username.is_empty() {
            return Ok(username);
        }
        note = "Username cannot be empty.";
    }
}

pub async fn connect(
    profile: &SessionProfile,
    jumps: &[SessionProfile],
    size: (u16, u16),
    prompter: &AuthPrompter<'_>,
) -> Result<ConnectOutcome<SshConnection>> {
    let Transport { handle, hops } = match connect_handle(profile, jumps, prompter).await? {
        ConnectOutcome::Ready(transport) => transport,
        ConnectOutcome::HostKeyChanged(change) => {
            return Ok(ConnectOutcome::HostKeyChanged(change));
        }
    };
    let transport = SessionTransport {
        handle: Arc::new(handle),
        hops: Some(hops),
    };

    Ok(ConnectOutcome::Ready(
        open_shell(transport, profile, size).await?,
    ))
}

/// Requests one interactive shell — a channel with a PTY on it — of an
/// authenticated transport.
async fn open_shell(
    transport: SessionTransport,
    profile: &SessionProfile,
    (cols, rows): (u16, u16),
) -> Result<SshConnection> {
    let channel = transport.handle.channel_open_session().await?;
    channel
        .request_pty(
            true,
            "xterm-256color",
            u32::from(cols),
            u32::from(rows),
            0,
            0,
            &[],
        )
        .await?;
    // Servers may ignore environment requests, but those that accept them let
    // modern CLI applications select their 24-bit color output automatically.
    let _ = channel.set_env(false, "COLORTERM", "truecolor").await;
    let _ = channel.set_env(false, "TERM_PROGRAM", "EdgeTerm").await;
    // The locale the profile asks the server for, so its `ls` prints UTF-8
    // rather than octal escapes (issue #39). Applied by servers configured
    // with `AcceptEnv LANG`; see `locale::ssh_lang` for why only a locale
    // the user named is sent.
    if let Some(lang) = locale::ssh_lang(profile) {
        let _ = channel.set_env(false, "LANG", lang).await;
    }
    channel.request_shell(true).await?;

    Ok(SshConnection { transport, channel })
}

/// Opens an SFTP-only session: the same SSH handshake and authentication as a
/// shell session, but no channel is requested up front. The SFTP subsystem is
/// opened lazily on the first file request, exactly as it is for a shell
/// session's Filer.
pub async fn connect_sftp(
    profile: &SessionProfile,
    jumps: &[SessionProfile],
    prompter: &AuthPrompter<'_>,
) -> Result<ConnectOutcome<SftpConnection>> {
    match connect_handle(profile, jumps, prompter).await? {
        ConnectOutcome::Ready(Transport { handle, hops }) => {
            Ok(ConnectOutcome::Ready(SftpConnection {
                transport: SessionTransport {
                    handle: Arc::new(handle),
                    hops: Some(hops),
                },
            }))
        }
        ConnectOutcome::HostKeyChanged(change) => Ok(ConnectOutcome::HostKeyChanged(change)),
    }
}

/// Authenticates one hop. The profile's own method goes first; a server that
/// answers it with "not enough, continue with keyboard-interactive" — the
/// shape every SSH MFA deployment takes, whether the second factor is a TOTP
/// code, a push, or a menu — is then followed through `keyboard_interactive`,
/// which asks the user for each round.
///
/// `address` is the `host:port` being authenticated against, which is a jump
/// host for every hop but the last, so the user can see who is asking.
async fn authenticate<H: client::Handler>(
    handle: &mut Handle<H>,
    profile: &SessionProfile,
    username: &str,
    address: &str,
    prompter: &AuthPrompter<'_>,
) -> Result<()> {
    // Every SSH client opens with the "none" method: it is how the server is
    // asked which methods it will accept, and a server that requires no
    // authentication at all answers it with success instead of a method list.
    // A router whose root password was never set is exactly that case
    // (issue #37) — dropbear lets "none" through for a blank password but
    // refuses the empty password that would be sent below, so a device every
    // other client walks into was the one EdgeTerm could not log in to.
    let AuthResult::Failure {
        remaining_methods: offered,
        ..
    } = handle.authenticate_none(username).await?
    else {
        return Ok(());
    };

    let auth = profile.auth.unwrap_or_default();
    let password = profile
        .password
        .clone()
        .filter(|password| !password.is_empty());
    // What the keyboard-interactive rounds may answer a password question
    // with, and the line to show above the first question put to the user.
    let mut saved = None;
    let mut note = "";
    let result = match auth {
        AuthKind::Password => {
            let outcome =
                password_method(handle, username, address, prompter, &offered, password).await?;
            saved = outcome.saved;
            note = outcome.note;
            outcome.result
        }
        AuthKind::PublicKey => {
            let path = profile
                .private_key_path
                .clone()
                .filter(|p| !p.is_empty())
                .ok_or_else(|| AppError::new("public-key auth needs a private key path"))?;
            let path = crate::fs_local::expand_tilde(&path);
            let passphrase = profile.passphrase.as_deref().filter(|p| !p.is_empty());
            let key = russh::keys::load_secret_key(&path, passphrase)
                .map_err(|e| AppError::new(format!("cannot load {path}: {e}")))?;
            // Modern servers reject SHA-1 RSA signatures; ask the server which
            // hash it accepts before signing.
            let hash = handle.best_supported_rsa_hash().await?.flatten();
            handle
                .authenticate_publickey(username, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await?
        }
        AuthKind::Agent => authenticate_agent(handle, username).await?,
    };

    let AuthResult::Failure {
        remaining_methods,
        partial_success,
    } = result
    else {
        return Ok(());
    };

    if remaining_methods.contains(&MethodKind::KeyboardInteractive) {
        // Only a password not yet refused answers the server's password
        // question; see `saved_answer`.
        return keyboard_interactive(handle, username, address, prompter, saved, note).await;
    }
    Err(auth_failure(
        auth,
        username,
        partial_success,
        &remaining_methods,
    ))
}

/// Where the `password` method left the login.
struct PasswordOutcome {
    result: AuthResult,
    /// A password the server has not refused, for a keyboard-interactive
    /// round that asks for it again.
    saved: Option<String>,
    /// Shown above the next question the user is asked.
    note: &'static str,
}

/// Runs the `password` method for a profile that may or may not hold one
/// (issue #88: a password that rotates centrally is better typed than saved
/// in thirty profiles). A saved password is tried once; a refused one is
/// never sent again, since every refusal counts toward the account's lockout.
/// When the profile holds no password, or its password was refused, a server
/// that also runs keyboard-interactive asks for it there itself; one that
/// runs only `password` would otherwise end the login with nothing asked, so
/// the user is asked here.
async fn password_method<H: client::Handler>(
    handle: &mut Handle<H>,
    username: &str,
    address: &str,
    prompter: &AuthPrompter<'_>,
    offered: &MethodSet,
    password: Option<String>,
) -> Result<PasswordOutcome> {
    let interactive = |methods: &MethodSet| methods.contains(&MethodKind::KeyboardInteractive);
    if !offered.contains(&MethodKind::Password) {
        // The server checks the password in a keyboard-interactive round, if
        // anywhere; the saved one answers it there.
        return Ok(PasswordOutcome {
            result: AuthResult::Failure {
                remaining_methods: offered.clone(),
                partial_success: false,
            },
            saved: password,
            note: "",
        });
    }

    let mut note = "";
    if let Some(password) = password {
        let result = handle
            .authenticate_password(username, password.clone())
            .await?;
        let AuthResult::Failure {
            remaining_methods,
            partial_success: false,
        } = &result
        else {
            return Ok(PasswordOutcome {
                result,
                saved: Some(password),
                note: "",
            });
        };
        note = SAVED_PASSWORD_REJECTED;
        if interactive(remaining_methods) || !remaining_methods.contains(&MethodKind::Password) {
            return Ok(PasswordOutcome {
                result,
                saved: None,
                note,
            });
        }
    } else if interactive(offered) {
        return Ok(PasswordOutcome {
            result: AuthResult::Failure {
                remaining_methods: offered.clone(),
                partial_success: false,
            },
            saved: None,
            note: "",
        });
    }

    let mut attempt = 0;
    loop {
        attempt += 1;
        let challenge = Challenge {
            address: address.to_string(),
            username: username.to_string(),
            name: "Password Required".to_string(),
            instructions: note.to_string(),
            prompts: vec![AuthPromptField {
                prompt: "Password:".to_string(),
                echo: false,
            }],
        };
        let Some(answers) = prompter.ask(challenge).await? else {
            return Err(AppError::new(format!(
                "authentication for {username} was cancelled"
            )));
        };
        let password = answers.into_iter().next().unwrap_or_default();
        let result = handle
            .authenticate_password(username, password.clone())
            .await?;
        match &result {
            AuthResult::Failure {
                remaining_methods,
                partial_success: false,
            } => {
                if attempt < PASSWORD_ATTEMPTS && remaining_methods.contains(&MethodKind::Password)
                {
                    note = "Permission denied, please try again.";
                    continue;
                }
                return Ok(PasswordOutcome {
                    result,
                    saved: None,
                    note: "",
                });
            }
            _ => {
                return Ok(PasswordOutcome {
                    result,
                    saved: Some(password),
                    note: "",
                });
            }
        }
    }
}

/// Why authentication stopped, when no method is left that EdgeTerm can run.
fn auth_failure(
    auth: AuthKind,
    username: &str,
    partial_success: bool,
    remaining_methods: &MethodSet,
) -> AppError {
    let method = match auth {
        AuthKind::Password => "password",
        AuthKind::PublicKey => "public key",
        AuthKind::Agent => "agent",
    };
    if partial_success {
        // The credential was accepted; the account simply needs another
        // factor, and the server offers no way to supply it here.
        let remaining = remaining_methods
            .iter()
            .map(<&str>::from)
            .collect::<Vec<_>>()
            .join(", ");
        return AppError::new(format!(
            "the {method} was accepted for {username}, but the server requires another \
             authentication factor and offers only: {remaining}"
        ));
    }
    AppError::new(match auth {
        AuthKind::Agent => format!("no identity in the ssh agent was accepted for {username}"),
        _ => format!("authentication failed for {username} ({method})"),
    })
}

/// Runs SSH's `keyboard-interactive` method (RFC 4256) to its end: the server
/// asks questions in rounds, each round is answered, and the server finally
/// accepts or refuses. Providers split a password, a one-time code, a push
/// confirmation and a menu choice over separate rounds, so the loop keeps
/// going until the server stops asking.
async fn keyboard_interactive<H: client::Handler>(
    handle: &mut Handle<H>,
    username: &str,
    address: &str,
    prompter: &AuthPrompter<'_>,
    mut saved_password: Option<String>,
    note: &str,
) -> Result<()> {
    let mut reply = handle
        .authenticate_keyboard_interactive_start(username, None)
        .await?;
    // A round with nothing to answer only carries text ("a push was sent").
    // Keep it for the next round that does ask, so the user still reads it.
    let mut carried = note.to_string();
    for _ in 0..MAX_AUTH_ROUNDS {
        let (name, instructions, prompts) = match reply {
            KeyboardInteractiveAuthResponse::Success => return Ok(()),
            KeyboardInteractiveAuthResponse::Failure { .. } => {
                return Err(AppError::new(format!(
                    "the server rejected the verification response for {username}"
                )));
            }
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => (name, instructions, prompts),
        };

        let answers = if prompts.is_empty() {
            carried = text_block(&[&carried, &name, &instructions]);
            Vec::new()
        } else if let Some(password) = saved_answer(&prompts, &mut saved_password) {
            vec![password]
        } else {
            let challenge = Challenge {
                address: address.to_string(),
                username: username.to_string(),
                name,
                instructions: text_block(&[&carried, &instructions]),
                prompts: prompts
                    .iter()
                    .map(|prompt| AuthPromptField {
                        prompt: prompt.prompt.clone(),
                        echo: prompt.echo,
                    })
                    .collect(),
            };
            carried.clear();
            match prompter.ask(challenge).await? {
                Some(answers) => answers,
                None => {
                    return Err(AppError::new(format!(
                        "authentication for {username} was cancelled"
                    )));
                }
            }
        };
        reply = handle
            .authenticate_keyboard_interactive_respond(answers)
            .await?;
    }
    Err(AppError::new(format!(
        "the server asked {username} for more than {MAX_AUTH_ROUNDS} rounds of verification"
    )))
}

/// The saved password, but only where the server is asking for exactly that:
/// a single hidden answer to a question that names a password. A one-time
/// code, a push confirmation or a menu choice is not in the profile, and the
/// account password must never be sent in answer to one.
fn saved_answer(prompts: &[Prompt], saved: &mut Option<String>) -> Option<String> {
    let [only] = prompts else { return None };
    if only.echo || !only.prompt.to_lowercase().contains("password") {
        return None;
    }
    saved.take()
}

/// Joins the parts a server supplies as one block of text, dropping the empty
/// ones — most servers leave both the name and the instructions blank.
fn text_block(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Offers the agent's identities in turn. A key the server accepts outright
/// ends the loop, and so does one it accepts pending another factor: that is
/// the identity the session continues with.
async fn authenticate_agent<H: client::Handler>(
    handle: &mut Handle<H>,
    username: &str,
) -> Result<AuthResult> {
    let mut agent = connect_agent().await?;
    let identities = agent
        .request_identities()
        .await
        .map_err(|e| AppError::new(format!("the ssh agent has no usable identities: {e}")))?;
    if identities.is_empty() {
        return Err(AppError::new("the ssh agent holds no identities"));
    }

    let hash = handle.best_supported_rsa_hash().await?.flatten();
    let mut last = AuthResult::Failure {
        remaining_methods: MethodSet::empty(),
        partial_success: false,
    };
    for identity in identities {
        let key = match &identity {
            russh::keys::agent::AgentIdentity::PublicKey { key, .. } => key.clone(),
            russh::keys::agent::AgentIdentity::Certificate { certificate, .. } => {
                PublicKey::from(certificate.public_key().clone())
            }
        };
        let result = handle
            .authenticate_publickey_with(username, key, hash, &mut agent)
            .await
            .map_err(|e| AppError::new(format!("agent authentication failed: {e}")))?;
        match result {
            AuthResult::Success => return Ok(result),
            AuthResult::Failure {
                partial_success: true,
                ..
            } => return Ok(result),
            AuthResult::Failure { .. } => last = result,
        }
    }
    Ok(last)
}

type DynamicAgentClient = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

#[cfg(unix)]
async fn connect_agent() -> Result<DynamicAgentClient> {
    AgentClient::connect_env()
        .await
        .map(AgentClient::dynamic)
        .map_err(|e| AppError::new(format!("cannot reach the ssh agent: {e}")))
}

#[cfg(windows)]
async fn connect_agent() -> Result<DynamicAgentClient> {
    // Windows OpenSSH exposes its agent through this named pipe. Respect an
    // explicit SSH_AUTH_SOCK first so compatible third-party agents can
    // override it, then fall back to PuTTY's Pageant transport.
    let pipe =
        std::env::var_os("SSH_AUTH_SOCK").unwrap_or_else(|| r"\\.\pipe\openssh-ssh-agent".into());
    let named_pipe_error = match AgentClient::connect_named_pipe(&pipe).await {
        Ok(agent) => return Ok(agent.dynamic()),
        Err(error) => error,
    };

    match AgentClient::connect_pageant().await {
        Ok(agent) => Ok(agent.dynamic()),
        Err(pageant_error) => Err(AppError::new(format!(
            "cannot reach a Windows SSH agent (OpenSSH: {named_pipe_error}; Pageant: {pageant_error})"
        ))),
    }
}

/// Drives one SSH shell session: pumps channel output to the UI and applies
/// commands coming back from it. `recorder` is the session's recording,
/// when the profile asked for one; it is fed here and closed with the task.
pub fn spawn(
    app: AppHandle,
    id: String,
    conn: SshConnection,
    mut rx: UnboundedReceiver<SessionCommand>,
    recorder: Option<Recorder>,
) {
    tauri::async_runtime::spawn(async move {
        let SshConnection { transport, channel } = conn;
        // Keep the transport and jump hosts alive until this session ends.
        let handle = transport.handle.clone();
        let (mut reader, writer) = channel.split();
        let mut pump = OutputPump::new(app.clone(), id.clone(), recorder);
        let mut sftp: Option<Arc<SftpSession>> = None;
        let mut exit_status: Option<u32> = None;
        // Set when the frontend asked for the close; see `emit_state`.
        let mut close_requested = false;

        emit_state(&app, &id, "connected", None);

        loop {
            tokio::select! {
                msg = reader.wait() => {
                    match msg {
                        Some(ChannelMsg::Data { data }) => pump.push(&data),
                        Some(ChannelMsg::ExtendedData { data, .. }) => pump.push(&data),
                        Some(ChannelMsg::ExitStatus { exit_status: code }) => exit_status = Some(code),
                        Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                        Some(_) => {}
                    }
                }
                cmd = rx.recv() => {
                    match cmd {
                        Some(SessionCommand::Write(data)) => {
                            if writer.data_bytes(data).await.is_err() {
                                break;
                            }
                        }
                        Some(SessionCommand::WriteConfirmed { data, reply }) => {
                            let result = writer.data_bytes(data).await.map_err(AppError::from);
                            let failed = result.is_err();
                            let _ = reply.send(result);
                            if failed {
                                break;
                            }
                        }
                        Some(SessionCommand::Resize { cols, rows }) => {
                            let _ = writer.window_change(cols as u32, rows as u32, 0, 0).await;
                        }
                        Some(SessionCommand::Sftp { request, reply }) => {
                            match ensure_sftp(&handle, &mut sftp).await {
                                Ok(session) => {
                                    // Run off the session loop so a large transfer
                                    // never stalls terminal output.
                                    tauri::async_runtime::spawn(async move {
                                        let _ = reply.send(run_sftp(session, request).await);
                                    });
                                }
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                }
                            }
                        }
                        Some(SessionCommand::QueryCwd { reply }) => {
                            // Its own exec channel, off the session loop, so
                            // the shell channel is neither written to nor
                            // held up.
                            let handle = handle.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = reply.send(remote_cwd(handle).await);
                            });
                        }
                        Some(SessionCommand::Close) | None => {
                            close_requested = true;
                            let _ = writer.eof().await;
                            let _ = writer.close().await;
                            break;
                        }
                    }
                }
                _ = tokio::time::sleep(FLUSH_INTERVAL), if !pump.is_empty() => pump.flush(),
            }
        }

        pump.flush();
        if !close_requested {
            emit_state(
                &app,
                &id,
                "closed",
                exit_status.map(|c| format!("exit status {c}")),
            );
        }
        // Close this session's connection and its jump hosts.
        drop(handle);
        drop(transport);
    });
}

/// Drives an SFTP-only session. There is no shell channel to pump, so the loop
/// serves file requests off the SFTP subsystem and periodically checks that the
/// transport is still up. Like the other file backends it does not announce
/// "connected" itself — the frontend records that when `open_session` returns,
/// after the manager has the command handle, so the file pane's first request
/// cannot race the insertion (see `emit_state`).
pub fn spawn_sftp(
    app: AppHandle,
    id: String,
    conn: SftpConnection,
    mut rx: UnboundedReceiver<SessionCommand>,
) {
    tauri::async_runtime::spawn(async move {
        let SftpConnection { transport } = conn;
        let handle = transport.handle.clone();
        let mut sftp: Option<Arc<SftpSession>> = None;
        // Set when the frontend asked for the close; see `emit_state`.
        let mut close_requested = false;

        loop {
            tokio::select! {
                cmd = rx.recv() => {
                    match cmd {
                        Some(SessionCommand::Sftp { request, reply }) => {
                            match ensure_sftp(&handle, &mut sftp).await {
                                Ok(session) => {
                                    // Run off the session loop so a large
                                    // transfer never stalls the next request.
                                    tauri::async_runtime::spawn(async move {
                                        let _ = reply.send(run_sftp(session, request).await);
                                    });
                                }
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                }
                            }
                        }
                        Some(SessionCommand::Close) | None => {
                            close_requested = true;
                            break;
                        }
                        // A file-only session has no terminal, so keyboard
                        // input and resize map to nothing and binary terminal
                        // data is rejected, matching the other file backends.
                        Some(other) => super::reject_unsupported(other, crate::model::SessionKind::Sftp),
                    }
                }
                _ = tokio::time::sleep(SFTP_HEALTH_INTERVAL) => {
                    if handle.is_closed() {
                        break;
                    }
                }
            }
        }

        if !close_requested {
            emit_state(&app, &id, "closed", None);
        }
        // Close this session's connection and its jump hosts.
        drop(handle);
        drop(transport);
    });
}

/// How long the server gets to answer a working-directory query; `grep`
/// over `/proc/*/environ` takes milliseconds, so this only bounds a stuck
/// login shell.
const REMOTE_CWD_TIMEOUT: Duration = Duration::from_secs(5);

/// Asks the server for the working directory of the shell's foreground job
/// (see `session::cwd`) over a fresh exec channel of the same connection.
async fn remote_cwd(handle: Arc<Handle<Client>>) -> Result<String> {
    let query = async {
        let mut channel = handle.channel_open_session().await?;
        // `sh` takes the script on stdin, so the user's login shell — which
        // sshd runs the command line through, and which may be csh or fish
        // — never has to parse POSIX syntax.
        channel.exec(true, "sh").await?;
        channel
            .data_bytes(super::cwd::REMOTE_CWD_SCRIPT.as_bytes().to_vec())
            .await?;
        channel.eof().await?;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut status = None;
        // OpenSSH sends exit-status before eof and close, but not every
        // server keeps that order; close (or a dropped channel) is the end.
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => stdout.extend_from_slice(&data),
                ChannelMsg::ExtendedData { data, .. } => stderr.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok::<_, AppError>((stdout, stderr, status))
    };
    let (stdout, stderr, status) = tokio::time::timeout(REMOTE_CWD_TIMEOUT, query)
        .await
        .map_err(|_| {
            AppError::new(format!(
                "the server did not answer the working-directory query within {}s",
                REMOTE_CWD_TIMEOUT.as_secs()
            ))
        })??;
    super::cwd::parse_remote_cwd(
        &String::from_utf8_lossy(&stdout),
        &String::from_utf8_lossy(&stderr),
        status,
    )
}

async fn ensure_sftp(
    handle: &Handle<Client>,
    slot: &mut Option<Arc<SftpSession>>,
) -> Result<Arc<SftpSession>> {
    if let Some(existing) = slot {
        return Ok(existing.clone());
    }
    let mut channel = handle.channel_open_session().await?;
    channel.request_subsystem(true, "sftp").await?;
    // `request_subsystem` only sends the request. Wait for the server's
    // answer before speaking SFTP: a server without the subsystem refuses at
    // once, while the SFTP handshake would wait out russh-sftp's request
    // timeout for a version that never comes — and this runs inside a shell
    // session's loop, so its terminal froze for that long on every Filer
    // request (found with several tabs on one connection, issue #73).
    let answer = tokio::time::timeout(SFTP_SUBSYSTEM_TIMEOUT, async {
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => return true,
                Some(ChannelMsg::Failure)
                | Some(ChannelMsg::Close)
                | Some(ChannelMsg::Eof)
                | None => return false,
                Some(_) => {}
            }
        }
    })
    .await;
    if answer != Ok(true) {
        // A plain `Channel` is not closed on drop; left open, every retry
        // would leave another session channel on the server.
        let _ = channel.close().await;
        return Err(AppError::new(
            "the server does not offer the sftp subsystem",
        ));
    }
    let session = SftpSession::new(channel.into_stream())
        .await
        .map_err(|e| AppError::new(format!("the server refused the sftp subsystem: {e}")))?;
    let session = Arc::new(session);
    *slot = Some(session.clone());
    Ok(session)
}

fn attr_owner(meta: &FileAttributes) -> Option<String> {
    meta.user
        .clone()
        .or_else(|| meta.uid.map(|uid| uid.to_string()))
}

fn attr_group(meta: &FileAttributes) -> Option<String> {
    meta.group
        .clone()
        .or_else(|| meta.gid.map(|gid| gid.to_string()))
}

async fn run_sftp(sftp: Arc<SftpSession>, request: SftpRequest) -> Result<SftpResponse> {
    match request {
        SftpRequest::Home => Ok(SftpResponse::Path(sftp.canonicalize(".").await?)),
        SftpRequest::List { path } => {
            let base = match sftp.canonicalize(path.clone()).await {
                Ok(p) => p,
                Err(_) => path,
            };
            let mut entries = Vec::new();
            for entry in sftp.read_dir(base.clone()).await? {
                let meta = entry.metadata();
                let name = entry.file_name();
                entries.push(FileEntry {
                    path: join_remote(&base, &name),
                    name,
                    is_dir: entry.file_type().is_dir(),
                    is_symlink: meta.file_type().is_symlink(),
                    size: meta.size.unwrap_or(0),
                    modified: meta.mtime.map(|t| t as i64),
                    permissions: meta.permissions,
                    owner: attr_owner(&meta),
                    group: attr_group(&meta),
                });
            }
            sort_entries(&mut entries);
            Ok(SftpResponse::Listing(DirListing {
                path: base,
                entries,
            }))
        }
        SftpRequest::Stat { path } => {
            let meta = sftp.symlink_metadata(path.clone()).await?;
            let file_type = meta.file_type();
            let is_symlink = file_type.is_symlink();
            let link_target = if is_symlink {
                sftp.read_link(path.clone()).await.ok()
            } else {
                None
            };
            Ok(SftpResponse::Properties(FileProperties {
                name: remote_entry_name(&path),
                path,
                is_dir: file_type.is_dir(),
                is_symlink,
                size: meta.size.unwrap_or(0),
                modified: meta.mtime.map(i64::from),
                accessed: meta.atime.map(i64::from),
                permissions: meta.permissions,
                owner: attr_owner(&meta),
                group: attr_group(&meta),
                link_target,
            }))
        }
        SftpRequest::SetPermissions { path, mode } => {
            if mode & !PERMISSION_MASK != 0 {
                return Err(AppError::new(format!("invalid permission mode: {mode:#o}")));
            }
            let current = sftp.symlink_metadata(path.clone()).await?;
            if current.file_type().is_symlink() {
                return Err(AppError::new(
                    "cannot change permissions of a symbolic link",
                ));
            }
            let mut attrs = FileAttributes::empty();
            attrs.permissions = Some(mode);
            sftp.set_metadata(path, attrs).await?;
            Ok(SftpResponse::Done)
        }
        SftpRequest::Mkdir { path } => {
            sftp.create_dir(path).await?;
            Ok(SftpResponse::Done)
        }
        SftpRequest::CreateFile { path } => {
            // EXCLUDE makes the server reject the open when the path exists,
            // so a typo in the name can never truncate a real file.
            let mut file = sftp
                .open_with_flags(
                    path,
                    OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUDE,
                )
                .await?;
            file.shutdown().await?;
            Ok(SftpResponse::Done)
        }
        SftpRequest::Remove { path, is_dir } => {
            if is_dir {
                sftp.remove_dir(path).await?;
            } else {
                sftp.remove_file(path).await?;
            }
            Ok(SftpResponse::Done)
        }
        SftpRequest::Rename { from, to } => {
            sftp.rename(from, to).await?;
            Ok(SftpResponse::Done)
        }
        SftpRequest::Download {
            remote,
            local,
            progress,
            cancel,
        } => {
            download_file(&sftp, &remote, &local, &progress, &cancel).await?;
            Ok(SftpResponse::Done)
        }
        SftpRequest::DownloadDirectory {
            remote,
            local,
            progress,
            cancel,
        } => {
            download_directory(&sftp, &remote, &local, &progress, &cancel).await?;
            Ok(SftpResponse::Done)
        }
        SftpRequest::Upload {
            local,
            remote,
            progress,
            cancel,
        } => {
            upload_file(&sftp, &local, &remote, &progress, &cancel).await?;
            Ok(SftpResponse::Done)
        }
        SftpRequest::UploadDirectory {
            local,
            remote,
            progress,
            cancel,
        } => {
            upload_directory(&sftp, &local, &remote, &progress, &cancel).await?;
            Ok(SftpResponse::Done)
        }
    }
}

async fn download_file(
    sftp: &SftpSession,
    remote: &str,
    local: &str,
    progress: &tauri::ipc::Channel<TransferProgress>,
    cancel: &CancelFlag,
) -> Result<()> {
    let total = sftp.metadata(remote).await?.size.unwrap_or(0);
    let mut reporter = ProgressReporter::begin(progress, total);
    let transferred = copy_remote_file(sftp, remote, Path::new(local), cancel, |transferred| {
        reporter.update(transferred);
    })
    .await?;
    reporter.finish(transferred);
    Ok(())
}

struct SftpDownloadJob {
    remote: String,
    local: PathBuf,
}

async fn download_directory(
    sftp: &SftpSession,
    remote: &str,
    local: &str,
    progress: &tauri::ipc::Channel<TransferProgress>,
    cancel: &CancelFlag,
) -> Result<()> {
    let local_root = PathBuf::from(local);
    let mut pending = vec![(remote.to_string(), local_root.clone())];
    let mut directories = vec![local_root];
    let mut files = Vec::new();
    let mut total = 0_u64;

    // Metadata-only plan first so progress covers the whole tree. Contents
    // are still copied one file at a time through the fixed 1 MiB buffer.
    while let Some((remote_dir, local_dir)) = pending.pop() {
        cancel.check()?;
        for entry in sftp.read_dir(remote_dir.clone()).await? {
            let name = entry.file_name();
            if matches!(name.as_str(), "." | "..") {
                continue;
            }
            let local_child = safe_local_child(&local_dir, &name)?;
            let remote_child = join_remote(&remote_dir, &name);
            let mut file_type = entry.file_type();
            let mut size = entry.metadata().size.unwrap_or(0);
            if file_type.is_symlink() {
                // Follow links to files; skip dangling links and links to
                // directories, which could loop back into an ancestor.
                match sftp.metadata(remote_child.clone()).await {
                    Ok(target) => {
                        file_type = target.file_type();
                        size = target.size.unwrap_or(0);
                    }
                    Err(SftpError::Status(status))
                        if status.status_code == StatusCode::NoSuchFile =>
                    {
                        continue
                    }
                    Err(error) => return Err(error.into()),
                }
                if file_type.is_dir() {
                    continue;
                }
            }

            if file_type.is_dir() {
                directories.push(local_child.clone());
                pending.push((remote_child, local_child));
            } else {
                total = total.checked_add(size).ok_or_else(|| {
                    AppError::new("remote folder is too large to report transfer progress")
                })?;
                files.push(SftpDownloadJob {
                    remote: remote_child,
                    local: local_child,
                });
            }
        }
    }

    let files = tokio::task::spawn_blocking(move || -> Result<Vec<SftpDownloadJob>> {
        for directory in &directories {
            ensure_local_directory(directory)?;
        }
        for file in &files {
            validate_local_file_target(&file.local)?;
        }
        Ok(files)
    })
    .await
    .map_err(|error| AppError::new(format!("local folder preparation failed: {error}")))??;

    let mut reporter = ProgressReporter::begin(progress, total);
    let mut transferred = 0_u64;
    for file in files {
        let completed_before_file = transferred;
        let copied = copy_remote_file(
            sftp,
            &file.remote,
            &file.local,
            cancel,
            |file_transferred| {
                reporter.update(completed_before_file.saturating_add(file_transferred));
            },
        )
        .await?;
        transferred = transferred.saturating_add(copied);
    }
    reporter.finish(transferred);
    Ok(())
}

async fn copy_remote_file<F>(
    sftp: &SftpSession,
    remote: &str,
    local: &Path,
    cancel: &CancelFlag,
    on_chunk: F,
) -> Result<u64>
where
    F: FnMut(u64),
{
    let mut source = sftp.open(remote).await?;
    let mut target = tokio::fs::File::create(local).await?;
    let copied = copy_in_chunks(&mut source, &mut target, cancel, on_chunk).await;
    let transferred = match copied {
        Ok(transferred) => transferred,
        Err(error) => {
            // A cancelled copy leaves nothing behind: the truncated file
            // would pass for the real one.
            if cancel.is_cancelled() {
                let _ = source.close().await;
                drop(target);
                let _ = tokio::fs::remove_file(local).await;
            }
            return Err(error.into());
        }
    };
    target.flush().await?;
    source.close().await?;
    Ok(transferred)
}

async fn upload_file(
    sftp: &SftpSession,
    local: &str,
    remote: &str,
    progress: &tauri::ipc::Channel<TransferProgress>,
    cancel: &CancelFlag,
) -> Result<()> {
    let metadata = tokio::fs::metadata(local).await?;
    if !metadata.is_file() {
        return Err(AppError::new("only regular files can be uploaded"));
    }
    let mut reporter = ProgressReporter::begin(progress, metadata.len());
    let transferred = copy_local_file(sftp, Path::new(local), remote, cancel, |transferred| {
        reporter.update(transferred);
    })
    .await?;
    reporter.finish(transferred);
    Ok(())
}

async fn upload_directory(
    sftp: &SftpSession,
    local: &str,
    remote: &str,
    progress: &tauri::ipc::Channel<TransferProgress>,
    cancel: &CancelFlag,
) -> Result<()> {
    let local_root = PathBuf::from(local);
    let remote_root = remote.to_string();
    let plan = tokio::task::spawn_blocking(move || plan_local_upload(&local_root, &remote_root))
        .await
        .map_err(|error| AppError::new(format!("local folder scan failed: {error}")))??;

    for directory in &plan.directories {
        cancel.check()?;
        ensure_remote_directory(sftp, directory).await?;
    }

    let mut reporter = ProgressReporter::begin(progress, plan.total);
    let mut transferred = 0_u64;
    for file in plan.files {
        let completed_before_file = transferred;
        let copied = copy_local_file(
            sftp,
            &file.local,
            &file.remote,
            cancel,
            |file_transferred| {
                reporter.update(completed_before_file.saturating_add(file_transferred));
            },
        )
        .await?;
        transferred = transferred.saturating_add(copied);
    }
    reporter.finish(transferred);
    Ok(())
}

/// Accepts an existing remote directory so an upload can merge into it, and
/// refuses to write a tree through anything that is not a directory.
async fn ensure_remote_directory(sftp: &SftpSession, path: &str) -> Result<()> {
    match sftp.metadata(path.to_string()).await {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(()),
        Ok(_) => Err(AppError::new(format!(
            "remote path is not a folder: {path}"
        ))),
        Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {
            sftp.create_dir(path.to_string()).await?;
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

async fn copy_local_file<F>(
    sftp: &SftpSession,
    local: &Path,
    remote: &str,
    cancel: &CancelFlag,
    on_chunk: F,
) -> Result<u64>
where
    F: FnMut(u64),
{
    let mut source = tokio::fs::File::open(local).await?;
    let mut target = sftp.create(remote).await?;
    let copied = copy_in_chunks(&mut source, &mut target, cancel, on_chunk).await;
    let transferred = match copied {
        Ok(transferred) => transferred,
        Err(error) => {
            // A cancelled upload takes its half-written file off the server
            // too, once the handle is closed.
            if cancel.is_cancelled() {
                let _ = target.shutdown().await;
                let _ = sftp.remove_file(remote).await;
            }
            return Err(error.into());
        }
    };
    target.shutdown().await?;
    Ok(transferred)
}

/// Streams bytes through a fixed-size buffer so transfer memory usage is
/// independent of the file size. Stops between chunks once `cancel` is
/// raised, with the `Interrupted` error `CancelFlag::check_io` describes.
async fn copy_in_chunks<R, W, F>(
    source: &mut R,
    target: &mut W,
    cancel: &CancelFlag,
    mut on_chunk: F,
) -> std::io::Result<u64>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    F: FnMut(u64),
{
    let mut buffer = vec![0; TRANSFER_CHUNK_SIZE];
    let mut transferred = 0;

    loop {
        cancel.check_io()?;
        let count = source.read(&mut buffer).await?;
        if count == 0 {
            return Ok(transferred);
        }

        target.write_all(&buffer[..count]).await?;
        transferred += count as u64;
        on_chunk(transferred);
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    use ring::hmac;
    use russh::keys::ssh_key::public::{KeyData, RsaPublicKey};
    use russh::keys::ssh_key::Mpint;
    use russh::keys::PublicKey;

    use super::{
        add_host_key, auth_failure, authenticate, client_config, connect, connect_sftp,
        copy_in_chunks, ensure_sftp, handshake_failure, known_host_token, map_handshake_outcome,
        open_shell, replace_host_key, resolve_username, run_sftp, saved_answer, verify_host_key,
        AuthPrompter, CancelFlag, Client, ConnectOutcome, Handle, HandshakeError, Hops, Prompt,
        SessionTransport, SftpRequest, SftpResponse, LEGACY_CIPHERS, LEGACY_KEX, LEGACY_MACS,
        SAVED_PASSWORD_REJECTED, TRANSFER_CHUNK_SIZE,
    };
    use crate::model::{AuthKind, AuthPromptField, SessionKind, SessionProfile};
    use crate::session::auth::CannedAnswers;
    use parking_lot::Mutex;
    use russh::client;
    use russh::client::GexParams;
    use russh::kex::dh::groups::{DhGroup, DH_GROUP14};
    use russh::keys::ssh_key::private::Ed25519Keypair;
    use russh::keys::ssh_key::LineEnding;
    use russh::keys::PrivateKey;
    use russh::server::{Auth, Response};
    use russh::{cipher, kex, mac, AlgorithmKind, Names, Preferred};
    use russh::{ChannelMsg, MethodKind, MethodSet};
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::net::TcpListener;

    const HOST: &str = "192.0.2.10";
    const ED25519_A: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIIcCiNIPQD3zMS3LgYoVYM8VShLj/4dvS3+yBaPqfGSr";
    const ED25519_B: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFqCv2Sfw6yBfnn1kVkrFEMG076iC8w+NlmGZFBs70qQ";
    const ECDSA_A: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBN1WvqLHKYqgraIJhxCF5Wyfs5ByZSzklDNaeFRli6QJLB9MWfaa4AXNL6rX9oOgLyz/Ylv+J6q9M/fpDZmuSkU=";

    fn key(openssh: &str) -> PublicKey {
        PublicKey::from_openssh(openssh).expect("valid test key")
    }

    /// A known_hosts path inside a private temporary directory that is
    /// removed again on drop.
    struct KnownHosts(PathBuf);

    impl KnownHosts {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("edgeterm-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            KnownHosts(dir.join("known_hosts"))
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn write(&self, content: &str) {
            std::fs::write(&self.0, content).expect("write known_hosts");
        }

        fn read(&self) -> String {
            std::fs::read_to_string(&self.0).unwrap_or_default()
        }

        /// The recorded entries. russh may start a freshly created file with
        /// a blank line, which OpenSSH ignores, so blank lines are dropped.
        fn entries(&self) -> Vec<String> {
            self.read()
                .lines()
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect()
        }
    }

    impl Drop for KnownHosts {
        fn drop(&mut self) {
            if let Some(dir) = self.0.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    /// `user@host:port` from the environment variable `var`, as a profile
    /// authenticating with the private key named by `EDGETERM_TEST_KEY`.
    fn profile_from_env(var: &str) -> SessionProfile {
        let spec = std::env::var(var).unwrap_or_else(|_| panic!("{var} must be user@host:port"));
        let (user, address) = spec.split_once('@').expect("user@host:port");
        let (host, port) = address.rsplit_once(':').expect("user@host:port");
        let mut profile = crate::tests::profile(SessionKind::Ssh);
        profile.name = var.to_string();
        profile.host = Some(host.to_string());
        profile.port = Some(port.parse().expect("numeric port"));
        profile.username = Some(user.to_string());
        profile.auth = Some(AuthKind::PublicKey);
        profile.private_key_path = Some(
            std::env::var("EDGETERM_TEST_KEY").expect("EDGETERM_TEST_KEY names a private key"),
        );
        profile
    }

    /// End-to-end check of a tunnelled connection against real servers, so
    /// it is ignored by default. Run it with
    /// `EDGETERM_TEST_JUMP=user@host:port EDGETERM_TEST_TARGET=user@host:port
    /// EDGETERM_TEST_KEY=/path/to/key cargo test -- --ignored jump_host`.
    /// The target must be reachable from the jump host and both must accept
    /// the key. HOME is pointed at a scratch directory so the developer's
    /// own known_hosts is never touched.
    #[tokio::test]
    #[ignore]
    async fn shell_and_sftp_open_through_a_jump_host() {
        let jump = profile_from_env("EDGETERM_TEST_JUMP");
        let target = profile_from_env("EDGETERM_TEST_TARGET");
        let scratch = KnownHosts::new();
        let home = scratch.path().parent().expect("scratch dir").to_path_buf();
        std::fs::create_dir_all(home.join(".ssh")).expect("create .ssh");
        std::env::set_var("HOME", &home);
        // Both hops authenticate with a key; a server that asked anything
        // else would cancel rather than hang this test.
        let user = Mutex::new(CannedAnswers::default());
        let prompter = AuthPrompter::canned(&user);

        // A shell through the tunnel: what the shell prints comes back. The
        // marker is computed so the echoed command line cannot match it.
        let mut conn = match connect(&target, std::slice::from_ref(&jump), (80, 24), &prompter)
            .await
            .expect("connect through the jump host")
        {
            ConnectOutcome::Ready(conn) => conn,
            ConnectOutcome::HostKeyChanged(change) => panic!("{}", change.message),
        };
        conn.channel
            .data(&b"echo edgeterm-$((40+2)); exit\n"[..])
            .await
            .expect("send command");
        let mut output = Vec::new();
        let seen = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                match conn.channel.wait().await {
                    Some(ChannelMsg::Data { data }) => {
                        output.extend_from_slice(&data);
                        if output.windows(11).any(|w| w == b"edgeterm-42") {
                            break true;
                        }
                    }
                    Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break false,
                    Some(_) => {}
                }
            }
        })
        .await
        .expect("shell output within the timeout");
        assert!(
            seen,
            "marker missing from {}",
            String::from_utf8_lossy(&output)
        );
        drop(conn);

        // SFTP through the same kind of tunnel.
        let sftp = match connect_sftp(&target, std::slice::from_ref(&jump), &prompter)
            .await
            .expect("sftp through the jump host")
        {
            ConnectOutcome::Ready(conn) => conn,
            ConnectOutcome::HostKeyChanged(change) => panic!("{}", change.message),
        };
        let mut slot = None;
        let session = ensure_sftp(&sftp.transport.handle, &mut slot)
            .await
            .expect("sftp subsystem");
        match run_sftp(session, SftpRequest::List { path: "/".into() })
            .await
            .expect("list /")
        {
            SftpResponse::Listing(listing) => assert!(!listing.entries.is_empty()),
            other => panic!("unexpected response: {other:?}"),
        }
        drop(sftp);

        // Both hops went through the host key policy: each was learned.
        let known_hosts = std::fs::read_to_string(home.join(".ssh").join("known_hosts"))
            .expect("known_hosts was written");
        for hop in [&jump, &target] {
            let entry = format!("[{}]:{}", hop.host.as_deref().unwrap(), hop.port.unwrap());
            assert!(
                known_hosts.contains(&entry),
                "{entry} missing from {known_hosts}"
            );
        }

        // A target the jump host cannot reach is reported as such.
        let mut unreachable = target.clone();
        unreachable.port = Some(1);
        let error = connect(
            &unreachable,
            std::slice::from_ref(&jump),
            (80, 24),
            &prompter,
        )
        .await
        .err()
        .expect("port 1 is closed");
        assert!(error.to_string().contains("jump host"), "{error}");
    }

    /// End-to-end check of a cancelled download against a real server, so
    /// it is ignored by default. Run it with
    /// `EDGETERM_TEST_TARGET=user@host:port EDGETERM_TEST_KEY=/path/to/key
    /// EDGETERM_TEST_REMOTE_FILE=/path/on/server cargo test -- --ignored
    /// cancelled_download`. The remote file must take longer than a
    /// progress interval to copy: a few hundred MB on a local server.
    #[tokio::test]
    #[ignore]
    async fn a_cancelled_download_removes_its_partial_copy() {
        let target = profile_from_env("EDGETERM_TEST_TARGET");
        let remote = std::env::var("EDGETERM_TEST_REMOTE_FILE")
            .expect("EDGETERM_TEST_REMOTE_FILE names a large remote file");
        let scratch = KnownHosts::new();
        let home = scratch.path().parent().expect("scratch dir").to_path_buf();
        std::fs::create_dir_all(home.join(".ssh")).expect("create .ssh");
        std::env::set_var("HOME", &home);
        let user = Mutex::new(CannedAnswers::default());
        let prompter = AuthPrompter::canned(&user);

        let sftp = match connect_sftp(&target, &[], &prompter)
            .await
            .expect("sftp connection")
        {
            ConnectOutcome::Ready(conn) => conn,
            ConnectOutcome::HostKeyChanged(change) => panic!("{}", change.message),
        };
        let mut slot = None;
        let session = ensure_sftp(&sftp.transport.handle, &mut slot)
            .await
            .expect("sftp subsystem");

        // The first report is the 0-byte start; the second arrives once a
        // progress interval of copying has landed, and cancels the rest.
        let local = home.join("partial.bin");
        let cancel = CancelFlag::default();
        let reports = Arc::new(Mutex::new(0_u32));
        let progress = {
            let cancel = cancel.clone();
            let reports = reports.clone();
            tauri::ipc::Channel::new(move |_| {
                let mut reports = reports.lock();
                *reports += 1;
                if *reports == 2 {
                    cancel.cancel();
                }
                Ok(())
            })
        };
        let outcome = run_sftp(
            session,
            SftpRequest::Download {
                remote,
                local: local.to_string_lossy().into_owned(),
                progress,
                cancel,
            },
        )
        .await;
        drop(sftp);

        let error = outcome.expect_err("the download stops").to_string();
        assert!(error.contains("transfer cancelled"), "{error}");
        assert!(
            *reports.lock() >= 2,
            "the copy ran long enough to be cancelled"
        );
        assert!(!local.exists(), "the partial copy is removed");
    }

    #[test]
    fn unknown_host_is_learned_and_then_recognised() {
        let file = KnownHosts::new();

        verify_host_key(HOST, 22, &key(ED25519_A), file.path()).expect("first contact is accepted");
        assert_eq!(file.entries(), [format!("{HOST} {ED25519_A}")]);

        verify_host_key(HOST, 22, &key(ED25519_A), file.path()).expect("known key is accepted");
        assert_eq!(file.entries().len(), 1, "a known key is not recorded twice");
    }

    #[test]
    fn changed_key_of_the_same_algorithm_is_refused() {
        let file = KnownHosts::new();
        // The comment and blank line make sure the reported line number is
        // the real one in the file, not russh's index over entry lines.
        let before = format!("# leading comment\n\n{HOST} {ED25519_A}\n");
        file.write(&before);

        let err = verify_host_key(HOST, 22, &key(ED25519_B), file.path())
            .expect_err("a different key of the same algorithm is a change");
        match err {
            HandshakeError::HostKeyChanged {
                known_hosts,
                line,
                key: presented,
            } => {
                assert_eq!(known_hosts, file.path());
                assert_eq!(line, 3);
                assert_eq!(*presented, key(ED25519_B));
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert_eq!(file.read(), before, "a refused key is never recorded");
    }

    #[test]
    fn new_algorithm_for_a_known_host_is_learned() {
        let file = KnownHosts::new();
        file.write(&format!("{HOST} {ECDSA_A}\n"));

        verify_host_key(HOST, 22, &key(ED25519_A), file.path())
            .expect("a key of another algorithm is not a change");
        assert_eq!(
            file.entries(),
            [format!("{HOST} {ECDSA_A}"), format!("{HOST} {ED25519_A}")]
        );
    }

    #[test]
    fn accepting_a_changed_key_replaces_every_entry_for_the_host() {
        let file = KnownHosts::new();
        file.write(&format!(
            "# comment\nother.example {ED25519_B}\n{HOST} {ECDSA_A}\n\n{HOST} {ED25519_A}\n"
        ));

        replace_host_key(HOST, 22, &key(ED25519_B), file.path()).expect("replace");
        assert_eq!(
            file.entries(),
            [
                "# comment".to_string(),
                format!("other.example {ED25519_B}"),
                format!("{HOST} {ED25519_B}"),
            ]
        );
        verify_host_key(HOST, 22, &key(ED25519_B), file.path())
            .expect("the accepted key is now the known one");
    }

    #[test]
    fn non_default_port_is_recorded_in_bracket_form() {
        let file = KnownHosts::new();

        verify_host_key(HOST, 2222, &key(ED25519_A), file.path()).expect("first contact");
        assert_eq!(file.entries(), [format!("[{HOST}]:2222 {ED25519_A}")]);

        // The same host on the default port is a different entry, not a change.
        verify_host_key(HOST, 22, &key(ED25519_B), file.path()).expect("other port is unrelated");
        assert_eq!(file.entries().len(), 2);
    }

    fn rsa_test_key(bits: usize, fill: u8) -> PublicKey {
        assert_eq!(bits % 8, 0);
        let mut modulus = vec![fill; bits / 8];
        modulus[0] |= 0x80;
        if let Some(last) = modulus.last_mut() {
            *last |= 0x01;
        }
        let rsa = RsaPublicKey::new(
            Mpint::from_positive_bytes(&[0x01, 0x00, 0x01]),
            Mpint::from_positive_bytes(&modulus),
        )
        .expect("valid test RSA public key");
        PublicKey::from(KeyData::Rsa(rsa))
    }

    fn hashed_host_field(host: &str, port: u16, salt_byte: u8) -> String {
        let token = known_host_token(host, port).to_lowercase();
        let salt = [salt_byte; 20];
        let mac_key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
        let tag = hmac::sign(&mac_key, token.as_bytes());
        format!("|1|{}|{}", B64.encode(salt), B64.encode(tag.as_ref()))
    }

    /// Issue #129: a load-balanced VIP whose backend nodes hold different
    /// same-algorithm keys (e.g. 2048-bit RSA on line 6 and 3072-bit RSA on
    /// line 7) passes as soon as any matching entry equals the presented key,
    /// and reports the first conflicting line when none matches.
    #[test]
    fn multiple_same_algorithm_keys_for_one_host_match_any_entry() {
        let file = KnownHosts::new();
        let rsa_2048 = rsa_test_key(2048, 0x35);
        let rsa_3072 = rsa_test_key(3072, 0x6b);
        let rsa_4096 = rsa_test_key(4096, 0x9d);
        let rsa_2048_str = rsa_2048.to_openssh().expect("openssh 2048");
        let rsa_3072_str = rsa_3072.to_openssh().expect("openssh 3072");

        let before = format!(
            "# cluster known_hosts\n\
             bastion.example {ED25519_A}\n\
             \n\
             db.example {ECDSA_A}\n\
             # vip.example backends\n\
             vip.example {rsa_2048_str} node-a\n\
             vip.example {rsa_3072_str} node-b\n"
        );
        file.write(&before);

        verify_host_key("vip.example", 22, &rsa_2048, file.path())
            .expect("line 6 matches even though line 7 holds another RSA key");
        verify_host_key("vip.example", 22, &rsa_3072, file.path())
            .expect("line 7 matches even though line 6 failed first");
        assert_eq!(file.read(), before, "matching keys do not rewrite the file");

        let err = verify_host_key("vip.example", 22, &rsa_4096, file.path())
            .expect_err("a third unrecorded RSA key is refused");
        match err {
            HandshakeError::HostKeyChanged { line, key: k, .. } => {
                assert_eq!(line, 6, "reports the first conflicting line");
                assert_eq!(k.key_data(), rsa_4096.key_data());
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn hashed_known_hosts_entries_match_multiple_keys_and_replace_cleanly() {
        let file = KnownHosts::new();
        let ed_c = PublicKey::from(test_key(9).public_key().key_data().clone());
        let h1 = hashed_host_field("VIP.Example", 2222, 0x11);
        let h2 = hashed_host_field("vip.example", 2222, 0x22);
        let other = hashed_host_field("other.example", 22, 0x33);
        file.write(&format!(
            "{other} {ECDSA_A}\n{h1} {ED25519_A}\n{h2} {ED25519_B}\n"
        ));

        verify_host_key("vip.example", 2222, &key(ED25519_A), file.path())
            .expect("first hashed entry matches");
        verify_host_key("VIP.EXAMPLE", 2222, &key(ED25519_B), file.path())
            .expect("second hashed entry matches case-insensitively");

        match verify_host_key("vip.example", 2222, &ed_c, file.path()) {
            Err(HandshakeError::HostKeyChanged { line, .. }) => assert_eq!(line, 2),
            other => panic!("unexpected result: {other:?}"),
        }

        replace_host_key("vip.example", 2222, &ed_c, file.path()).expect("replace hashed");
        let ed_c_str = ed_c.to_openssh().expect("encode ed_c");
        assert_eq!(
            file.entries(),
            [
                format!("{other} {ECDSA_A}"),
                format!("[vip.example]:2222 {ed_c_str}"),
            ]
        );
    }

    #[test]
    fn patterns_wildcards_negations_comments_tabs_and_markers_follow_openssh() {
        let file = KnownHosts::new();
        // Includes leading whitespace comment, legacy SSHv1 numeric RSA line,
        // unsupported ssh-dss line, @cert-authority line, tab-separated fields
        // with trailing key comment, and wildcard + negated pattern.
        file.write(&format!(
            "  # indented comment\n\
             {HOST} 1024 65537 12345678901234567890 legacy-rsa1\n\
             {HOST} ssh-dss AAAAB3NzaC1kc3MAAACBAOg= legacy-dsa\n\
             @cert-authority *.corp.example {ED25519_B}\n\
             alias.corp.example,{HOST}\t\t{ED25519_A}   ops@bastion\n\
             *.corp.example,!excluded.corp.example {ECDSA_A}\n"
        ));

        verify_host_key(HOST, 22, &key(ED25519_A), file.path())
            .expect("wire key without comment matches entry with comment and tabs");
        verify_host_key("WEB-1.CORP.EXAMPLE", 22, &key(ECDSA_A), file.path())
            .expect("wildcard matches case-insensitively while @cert-authority is ignored");

        // Negated host is excluded from the wildcard, so first contact learns it.
        verify_host_key("excluded.corp.example", 22, &key(ED25519_A), file.path())
            .expect("negated pattern excludes host from wildcard conflict");
        assert!(
            file.entries()
                .last()
                .is_some_and(|line| line == &format!("excluded.corp.example {ED25519_A}")),
            "excluded host is learned as unknown"
        );

        // Replacing HOST keeps sibling alias on the comma-separated line;
        // replacing a wildcard-matched host appends `,!host` and keeps @cert-authority.
        replace_host_key(HOST, 22, &key(ED25519_B), file.path()).expect("replace comma member");
        replace_host_key("web-1.corp.example", 22, &key(ED25519_B), file.path())
            .expect("replace wildcard member");
        let lines = file.entries();
        assert!(lines.contains(&format!("@cert-authority *.corp.example {ED25519_B}")));
        assert!(lines.contains(&format!("alias.corp.example {ED25519_A}   ops@bastion")));
        assert!(lines.contains(&format!(
            "*.corp.example,!excluded.corp.example,!web-1.corp.example {ECDSA_A}"
        )));
        verify_host_key("web-2.corp.example", 22, &key(ECDSA_A), file.path())
            .expect("other wildcard hosts remain valid");
        verify_host_key("web-1.corp.example", 22, &key(ED25519_B), file.path())
            .expect("replaced wildcard host now uses its own new key");
    }

    #[test]
    fn revoked_key_is_refused_even_when_also_listed_as_trusted() {
        let file = KnownHosts::new();
        file.write(&format!(
            "{HOST} {ED25519_A}\n\
             @revoked other.example {ED25519_B}\n\
             @revoked * {ED25519_A}\n"
        ));

        match verify_host_key(HOST, 22, &key(ED25519_A), file.path()) {
            Err(HandshakeError::HostKeyRevoked { line, .. }) => assert_eq!(line, 3),
            other => panic!("expected HostKeyRevoked, got {other:?}"),
        }
        assert!(add_host_key(HOST, 22, &key(ED25519_A), file.path()).is_err());
        assert!(replace_host_key(HOST, 22, &key(ED25519_A), file.path()).is_err());

        // A per-host @revoked entry only revokes matching hosts.
        add_host_key(HOST, 22, &key(ED25519_B), file.path())
            .expect("key revoked only for other.example is allowed for HOST");
        match verify_host_key("other.example", 22, &key(ED25519_B), file.path()) {
            Err(HandshakeError::HostKeyRevoked { line, .. }) => assert_eq!(line, 2),
            other => panic!("expected HostKeyRevoked for other.example, got {other:?}"),
        }
    }

    #[test]
    fn adding_a_host_key_keeps_existing_keys_for_load_balanced_hosts() {
        let file = KnownHosts::new();

        verify_host_key(HOST, 22, &key(ED25519_A), file.path()).expect("learn node 1");
        assert!(matches!(
            verify_host_key(HOST, 22, &key(ED25519_B), file.path()),
            Err(HandshakeError::HostKeyChanged { line: 1, .. })
        ));

        add_host_key(HOST, 22, &key(ED25519_B), file.path())
            .expect("trust node 2 alongside node 1");
        add_host_key(HOST, 22, &key(ED25519_B), file.path())
            .expect("adding an already trusted key is idempotent");
        assert_eq!(
            file.entries(),
            [format!("{HOST} {ED25519_A}"), format!("{HOST} {ED25519_B}")]
        );

        verify_host_key(HOST, 22, &key(ED25519_A), file.path()).expect("node 1 still accepted");
        verify_host_key(HOST, 22, &key(ED25519_B), file.path()).expect("node 2 now accepted");
    }

    #[tokio::test]
    async fn copy_in_chunks_streams_large_inputs_with_a_bounded_buffer() {
        let payload = vec![0x5a; TRANSFER_CHUNK_SIZE * 3 + 17];
        let mut source = payload.as_slice();
        let mut target = Vec::new();
        let mut checkpoints = Vec::new();

        let transferred =
            copy_in_chunks(&mut source, &mut target, &CancelFlag::default(), |total| {
                checkpoints.push(total);
            })
            .await
            .expect("copy succeeds");

        assert_eq!(transferred, payload.len() as u64);
        assert_eq!(target, payload);
        assert_eq!(checkpoints.len(), 4);
        assert!(
            checkpoints
                .windows(2)
                .all(|pair| pair[1] - pair[0] <= TRANSFER_CHUNK_SIZE as u64),
            "no transfer step may exceed the fixed-size buffer"
        );
    }

    #[tokio::test]
    async fn a_cancelled_copy_stops_at_the_next_chunk() {
        let payload = vec![0x5a; TRANSFER_CHUNK_SIZE * 3];
        let mut source = payload.as_slice();
        let mut target = Vec::new();
        let cancel = CancelFlag::default();

        let error = copy_in_chunks(&mut source, &mut target, &cancel, |_| cancel.cancel())
            .await
            .expect_err("the copy stops once the flag is raised");

        assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
        assert_eq!(
            target.len(),
            TRANSFER_CHUNK_SIZE,
            "the chunk in flight still completes"
        );
    }

    // --- session transport lifetime ------------------------------------------

    /// A server that lets anyone in and counts its logins and shell channels.
    #[derive(Clone, Default)]
    struct ShellServer {
        logins: Arc<Mutex<usize>>,
        sessions: Arc<Mutex<usize>>,
        pty_sizes: Arc<Mutex<Vec<(u32, u32)>>>,
    }

    impl russh::server::Handler for ShellServer {
        type Error = russh::Error;

        async fn auth_none(&mut self, _user: &str) -> std::result::Result<Auth, Self::Error> {
            *self.logins.lock() += 1;
            Ok(Auth::Accept)
        }

        async fn channel_open_session(
            &mut self,
            _channel: russh::Channel<russh::server::Msg>,
            reply: russh::server::ChannelOpenHandle,
            _session: &mut russh::server::Session,
        ) -> std::result::Result<(), Self::Error> {
            *self.sessions.lock() += 1;
            reply.accept().await;
            Ok(())
        }

        async fn pty_request(
            &mut self,
            channel: russh::ChannelId,
            _term: &str,
            cols: u32,
            rows: u32,
            _pix_width: u32,
            _pix_height: u32,
            _modes: &[(russh::Pty, u32)],
            session: &mut russh::server::Session,
        ) -> std::result::Result<(), Self::Error> {
            self.pty_sizes.lock().push((cols, rows));
            session.channel_success(channel)
        }

        async fn shell_request(
            &mut self,
            channel: russh::ChannelId,
            session: &mut russh::server::Session,
        ) -> std::result::Result<(), Self::Error> {
            session.channel_success(channel)
        }
    }

    /// The profile a test session connects with: the local server, as the
    /// user the test server lets in.
    fn profile_for(address: SocketAddr) -> SessionProfile {
        let mut profile = crate::tests::profile(SessionKind::Ssh);
        profile.host = Some(address.ip().to_string());
        profile.port = Some(address.port());
        profile.username = Some("ops".into());
        profile
    }

    /// Logs in to `address` and hands back the session's transport.
    async fn transport_to(address: SocketAddr, known_hosts: &Path) -> SessionTransport {
        let mut handle = client::connect(
            Arc::new(client_config()),
            address,
            Client {
                host: "127.0.0.1".into(),
                port: address.port(),
                known_hosts: Some(known_hosts.to_path_buf()),
                disconnect_message: Arc::new(Mutex::new(None)),
            },
        )
        .await
        .expect("handshake");
        let user = Mutex::new(CannedAnswers::default());
        authenticate(
            &mut handle,
            &profile_for(address),
            "ops",
            "127.0.0.1",
            &AuthPrompter::canned(&user),
        )
        .await
        .expect("the server lets the session in");
        SessionTransport {
            handle: Arc::new(handle),
            hops: Some(Hops(Vec::new())),
        }
    }

    #[tokio::test]
    async fn a_shell_keeps_its_transport_alive_until_it_closes() {
        let file = KnownHosts::new();
        let server = ShellServer::default();
        let address = serve_once(server.clone(), Preferred::default()).await;
        let profile = profile_for(address);

        let transport = transport_to(address, file.path()).await;
        let handle = transport.handle.clone();
        let mut shell = open_shell(transport, &profile, (132, 43))
            .await
            .expect("open the shell");
        assert!(matches!(
            shell.channel.wait().await,
            Some(ChannelMsg::Success)
        ));

        assert_eq!(*server.logins.lock(), 1, "the login happened once");
        assert_eq!(*server.sessions.lock(), 1, "one shell channel was opened");
        assert_eq!(*server.pty_sizes.lock(), vec![(132, 43)]);
        assert!(!handle.is_closed(), "the shell keeps its connection alive");

        drop(shell);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !handle.is_closed() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("closing the shell disconnects its transport");
    }

    // --- keyboard-interactive authentication ---------------------------------

    /// A throwaway ed25519 key. The seed only has to be constant, not secret:
    /// these keys never leave the test process.
    fn test_key(seed: u8) -> PrivateKey {
        PrivateKey::from(Ed25519Keypair::from_seed(&[seed; 32]))
    }

    /// A private key file inside a private temporary directory that is
    /// removed again on drop, since a profile names its key by path.
    struct SecretKeyFile(PathBuf);

    impl SecretKeyFile {
        fn new(key: &PrivateKey) -> Self {
            let dir = std::env::temp_dir().join(format!("edgeterm-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            let path = dir.join("id_ed25519");
            let encoded = key.to_openssh(LineEnding::LF).expect("encode key");
            std::fs::write(&path, encoded.as_bytes()).expect("write key");
            SecretKeyFile(path)
        }

        fn path(&self) -> String {
            self.0.to_string_lossy().into_owned()
        }
    }

    impl Drop for SecretKeyFile {
        fn drop(&mut self) {
            if let Some(dir) = self.0.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    /// One keyboard-interactive round the test server runs: what it asks, and
    /// the answers it accepts.
    #[derive(Clone, Copy)]
    struct Round {
        instructions: &'static str,
        prompts: &'static [(&'static str, bool)],
        expected: &'static [&'static str],
    }

    /// How the test server answers the client's first authentication method.
    #[derive(Clone, Copy)]
    enum FirstReply {
        /// The credential is good, but the account needs the listed methods too.
        Partial(&'static [MethodKind]),
        /// The credential is refused; these methods are suggested instead.
        Refused(&'static [MethodKind]),
    }

    impl FirstReply {
        fn auth(self) -> Auth {
            let (methods, partial_success) = match self {
                FirstReply::Partial(methods) => (methods, true),
                FirstReply::Refused(methods) => (methods, false),
            };
            Auth::Reject {
                proceed_with_methods: Some(MethodSet::from(methods)),
                partial_success,
            }
        }
    }

    /// An SSH server that scripts one authentication exchange: it answers the
    /// client's first method, then runs the keyboard-interactive rounds and
    /// records every answer it received.
    #[derive(Clone)]
    struct AuthServer {
        first: FirstReply,
        rounds: &'static [Round],
        /// Whether the "none" method is granted, the way a device that has no
        /// password set does.
        open: bool,
        /// The methods a refused "none" lists; every method when unset.
        offered: Option<&'static [MethodKind]>,
        /// The password the `password` method accepts outright; any other
        /// password gets `first`.
        password: Option<&'static str>,
        /// The next round to ask.
        next: usize,
        answers: Arc<Mutex<Vec<Vec<String>>>>,
    }

    impl AuthServer {
        fn new(first: FirstReply, rounds: &'static [Round]) -> Self {
            Self {
                first,
                rounds,
                open: false,
                offered: None,
                password: None,
                next: 0,
                answers: Arc::new(Mutex::new(Vec::new())),
            }
        }

        /// A server that asks for no authentication at all.
        fn open() -> Self {
            Self {
                open: true,
                ..Self::new(FirstReply::Refused(&[MethodKind::Password]), &[])
            }
        }

        fn offering(self, offered: &'static [MethodKind]) -> Self {
            Self {
                offered: Some(offered),
                ..self
            }
        }

        fn accepting(self, password: &'static str) -> Self {
            Self {
                password: Some(password),
                ..self
            }
        }
    }

    impl russh::server::Handler for AuthServer {
        type Error = russh::Error;

        async fn auth_none(&mut self, _user: &str) -> std::result::Result<Auth, Self::Error> {
            if self.open {
                return Ok(Auth::Accept);
            }
            Ok(Auth::Reject {
                proceed_with_methods: self.offered.map(MethodSet::from),
                partial_success: false,
            })
        }

        async fn auth_publickey(
            &mut self,
            _user: &str,
            _key: &PublicKey,
        ) -> std::result::Result<Auth, Self::Error> {
            Ok(self.first.auth())
        }

        async fn auth_password(
            &mut self,
            _user: &str,
            password: &str,
        ) -> std::result::Result<Auth, Self::Error> {
            self.answers.lock().push(vec![password.to_string()]);
            if self.password == Some(password) {
                return Ok(Auth::Accept);
            }
            Ok(self.first.auth())
        }

        async fn auth_keyboard_interactive<'a>(
            &'a mut self,
            _user: &str,
            _submethods: &str,
            response: Option<Response<'a>>,
        ) -> std::result::Result<Auth, Self::Error> {
            if let Some(response) = response {
                let answers: Vec<String> = response
                    .map(|value| String::from_utf8_lossy(&value).into_owned())
                    .collect();
                let answered = self.rounds[self.next - 1];
                if !answers
                    .iter()
                    .map(String::as_str)
                    .eq(answered.expected.iter().copied())
                {
                    return Ok(Auth::reject());
                }
                self.answers.lock().push(answers);
            }
            let Some(round) = self.rounds.get(self.next) else {
                return Ok(Auth::Accept);
            };
            self.next += 1;
            Ok(Auth::Partial {
                name: "".into(),
                instructions: round.instructions.into(),
                prompts: round
                    .prompts
                    .iter()
                    .map(|(prompt, echo)| ((*prompt).into(), *echo))
                    .collect::<Vec<_>>()
                    .into(),
            })
        }
    }

    /// The host key policy has its own tests above; these run against a
    /// throwaway server whose key nothing has ever recorded.
    struct AcceptAnyKey;

    impl client::Handler for AcceptAnyKey {
        type Error = russh::Error;

        async fn check_server_key(
            &mut self,
            _key: &PublicKey,
        ) -> std::result::Result<bool, Self::Error> {
            Ok(true)
        }
    }

    /// Runs `server` on a loopback port for one connection, offering only the
    /// `preferred` algorithms.
    async fn serve_once<H>(server: H, preferred: Preferred) -> SocketAddr
    where
        H: russh::server::Handler + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("local address");
        let config = Arc::new(russh::server::Config {
            keys: vec![test_key(1)],
            auth_rejection_time: Duration::ZERO,
            preferred,
            ..Default::default()
        });
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            // A negotiation the client walks away from ends here with an
            // error; judging that is the test's business.
            if let Ok(session) = russh::server::run_stream(config, stream, server).await {
                let _ = session.await;
            }
        });
        address
    }

    /// Runs `server` on a loopback port for one connection and hands back a
    /// client transport that has finished the handshake but not authenticated.
    async fn handshake(server: AuthServer) -> Handle<AcceptAnyKey> {
        let address = serve_once(server, Preferred::default()).await;
        client::connect(Arc::new(client::Config::default()), address, AcceptAnyKey)
            .await
            .expect("handshake")
    }

    /// The SSH server of an old switch or router: it lets anyone in, and
    /// answers a group exchange with the 2048-bit group, the largest its
    /// moduli go. What it offers is up to `serve_once`.
    struct OldDevice;

    impl russh::server::Handler for OldDevice {
        type Error = russh::Error;

        async fn auth_none(&mut self, _user: &str) -> std::result::Result<Auth, Self::Error> {
            Ok(Auth::Accept)
        }

        async fn lookup_dh_gex_group(
            &mut self,
            _params: &GexParams,
        ) -> std::result::Result<Option<DhGroup>, Self::Error> {
            Ok(Some(DH_GROUP14.clone()))
        }
    }

    /// Accepts any host key and keeps what the latest key exchange settled
    /// on.
    #[derive(Clone, Default)]
    struct Negotiated(Arc<Mutex<Option<Names>>>);

    impl client::Handler for Negotiated {
        type Error = russh::Error;

        async fn check_server_key(
            &mut self,
            _key: &PublicKey,
        ) -> std::result::Result<bool, Self::Error> {
            Ok(true)
        }

        async fn kex_done(
            &mut self,
            _shared_secret: Option<&[u8]>,
            names: &Names,
            _session: &mut client::Session,
        ) -> std::result::Result<(), Self::Error> {
            *self.0.lock() = Some(names.clone());
            Ok(())
        }
    }

    /// Connects with `config` to an `OldDevice` offering `offered` and logs
    /// in, handing back what the connection settled on.
    async fn connect_to_old_device(
        offered: Preferred,
        config: client::Config,
    ) -> std::result::Result<Names, russh::Error> {
        let address = serve_once(OldDevice, offered).await;
        let negotiated = Negotiated::default();
        let mut handle = client::connect(Arc::new(config), address, negotiated.clone()).await?;
        let login = handle.authenticate_none("admin").await?;
        assert!(login.success(), "the device lets the session in");
        let names = negotiated.0.lock().clone();
        Ok(names.expect("a finished key exchange"))
    }

    /// A device with nothing newer than SHA-1 key exchange, CBC and SHA-1
    /// MACs (issue #60) is out of reach with russh's defaults and connects
    /// with EdgeTerm's lists.
    #[tokio::test]
    async fn a_device_that_only_speaks_legacy_algorithms_connects() {
        let offered = || Preferred {
            kex: vec![
                kex::DH_G14_SHA1,
                kex::EXTENSION_SUPPORT_AS_SERVER,
                kex::EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER,
            ]
            .into(),
            cipher: vec![cipher::AES_128_CBC].into(),
            mac: vec![mac::HMAC_SHA1].into(),
            ..Preferred::default()
        };

        let refused = connect_to_old_device(offered(), client::Config::default())
            .await
            .expect_err("russh's defaults share no key exchange method with the device");
        assert!(matches!(
            refused,
            russh::Error::NoCommonAlgo {
                kind: AlgorithmKind::Kex,
                ..
            }
        ));
        assert_eq!(
            handshake_failure(&refused),
            "no key exchange method in common with the server, which offers only: \
             diffie-hellman-group14-sha1"
        );

        let names = connect_to_old_device(offered(), client_config())
            .await
            .expect("EdgeTerm connects to the device");
        assert_eq!(names.kex, kex::DH_G14_SHA1);
        assert_eq!(names.cipher, cipher::AES_128_CBC);
        assert_eq!(names.client_mac, mac::HMAC_SHA1);
    }

    /// The H3C switch from issue #60 offers the NIST curves ahead of its SHA-1
    /// groups. Those are what it gets.
    #[tokio::test]
    async fn a_device_offering_nist_curves_gets_them_rather_than_sha1() {
        let offered = || Preferred {
            kex: vec![
                kex::ECDH_SHA2_NISTP256,
                kex::ECDH_SHA2_NISTP384,
                kex::DH_GEX_SHA1,
                kex::DH_G14_SHA1,
                kex::DH_G1_SHA1,
            ]
            .into(),
            ..Preferred::default()
        };

        assert!(
            connect_to_old_device(offered(), client::Config::default())
                .await
                .is_err(),
            "russh's defaults leave the switch out"
        );
        let names = connect_to_old_device(offered(), client_config())
            .await
            .expect("EdgeTerm connects to the switch");
        assert_eq!(names.kex, kex::ECDH_SHA2_NISTP256);
    }

    /// A group exchange is only sized once the method is settled, and russh
    /// asks for 3072 bits by default: a device whose largest group is 2048
    /// bits would fail the connection with no way back.
    #[tokio::test]
    async fn a_group_exchange_that_offers_a_2048_bit_group_connects() {
        let offered = || Preferred {
            kex: vec![kex::DH_GEX_SHA1].into(),
            ..Preferred::default()
        };

        let asking_for_3072_bits = client::Config {
            preferred: client_config().preferred,
            ..Default::default()
        };
        assert!(
            connect_to_old_device(offered(), asking_for_3072_bits)
                .await
                .is_err(),
            "a 2048-bit group is refused under russh's default floor"
        );
        let names = connect_to_old_device(offered(), client_config())
            .await
            .expect("EdgeTerm takes the 2048-bit group");
        assert_eq!(names.kex, kex::DH_GEX_SHA1);
    }

    /// A modern server never lands on a legacy algorithm just because it
    /// also supports one.
    #[tokio::test]
    async fn a_modern_server_is_not_connected_on_legacy_algorithms() {
        let offered = Preferred {
            kex: [
                client_config().preferred.kex.as_ref(),
                &[kex::EXTENSION_SUPPORT_AS_SERVER],
            ]
            .concat()
            .into(),
            ..client_config().preferred
        };
        let names = connect_to_old_device(offered, client_config())
            .await
            .expect("connects");
        assert!(!LEGACY_KEX.contains(&names.kex), "{names:?}");
        assert!(!LEGACY_CIPHERS.contains(&names.cipher), "{names:?}");
        assert!(!LEGACY_MACS.contains(&names.client_mac), "{names:?}");
    }

    /// EdgeTerm spells out its own lists, so a russh upgrade that adds an
    /// algorithm to its defaults must not slip by unoffered.
    #[test]
    fn every_algorithm_russh_offers_by_default_is_still_offered() {
        let ours = client_config().preferred;
        let defaults = Preferred::default();
        // Server-side markers mean nothing in a client's list.
        let server_markers = [
            kex::EXTENSION_SUPPORT_AS_SERVER,
            kex::EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER,
        ];
        for name in defaults.kex.iter() {
            assert!(
                ours.kex.contains(name) || server_markers.contains(name),
                "{name:?}"
            );
        }
        for name in defaults.cipher.iter() {
            assert!(ours.cipher.contains(name), "{name:?}");
        }
        for name in defaults.mac.iter() {
            assert!(ours.mac.contains(name), "{name:?}");
        }
        assert_eq!(ours.key, defaults.key);
    }

    fn public_key_profile(key: &SecretKeyFile) -> SessionProfile {
        let mut profile = crate::tests::profile(SessionKind::Ssh);
        profile.auth = Some(AuthKind::PublicKey);
        profile.private_key_path = Some(key.path());
        profile
    }

    /// The JumpServer/KoKo shape from issue #34: the key is accepted, the
    /// server then asks for a one-time code, and the login has to continue
    /// instead of failing as "public key rejected".
    #[tokio::test]
    async fn a_public_key_that_needs_a_verification_code_finishes_the_login() {
        const ROUNDS: &[Round] = &[
            Round {
                instructions: "",
                prompts: &[("Verification code: ", false)],
                expected: &["424242"],
            },
            // Providers also send rounds that ask nothing and only carry text.
            Round {
                instructions: "Approve the push on your phone.",
                prompts: &[],
                expected: &[],
            },
        ];
        let server = AuthServer::new(
            FirstReply::Partial(&[MethodKind::KeyboardInteractive]),
            ROUNDS,
        );
        let answers = server.answers.clone();
        let mut handle = handshake(server).await;

        let key = SecretKeyFile::new(&test_key(2));
        let user = Mutex::new(CannedAnswers::new([vec!["424242".to_string()]]));
        authenticate(
            &mut handle,
            &public_key_profile(&key),
            "alice",
            "mfa.example:22",
            &AuthPrompter::canned(&user),
        )
        .await
        .expect("the second factor completes the login");

        assert_eq!(
            *answers.lock(),
            vec![vec!["424242".to_string()], Vec::<String>::new()]
        );
        let user = user.lock();
        assert_eq!(
            user.asked().len(),
            1,
            "only the round that asks something reaches the user"
        );
        let asked = &user.asked()[0];
        assert_eq!(asked.address, "mfa.example:22");
        assert_eq!(asked.username, "alice");
        assert_eq!(
            asked.prompts,
            [AuthPromptField {
                prompt: "Verification code: ".into(),
                echo: false,
            }]
        );
    }

    /// A device that was never given a root password — an OpenWrt/dropbear
    /// router as it comes out of a flash (issue #37) — grants the "none"
    /// method. The login goes through on that alone: no credential is sent
    /// and the user is not asked for one.
    #[tokio::test]
    async fn a_server_that_asks_for_nothing_logs_straight_in() {
        let server = AuthServer::open();
        let answers = server.answers.clone();
        let mut handle = handshake(server).await;

        // The default profile: password authentication with nothing saved.
        let mut profile = crate::tests::profile(SessionKind::Ssh);
        profile.auth = Some(AuthKind::Password);

        let user = Mutex::new(CannedAnswers::default());
        authenticate(
            &mut handle,
            &profile,
            "root",
            "192.168.1.1:22",
            &AuthPrompter::canned(&user),
        )
        .await
        .expect("a server that asks for nothing lets the session in");

        assert!(
            answers.lock().is_empty(),
            "no password is sent to a server that already let the session in"
        );
        assert!(
            user.lock().asked().is_empty(),
            "nothing is asked of the user"
        );
    }

    /// A key the server simply refuses is still reported as a refused key,
    /// and nothing is asked of the user.
    #[tokio::test]
    async fn a_refused_public_key_is_reported_as_a_refused_key() {
        let mut handle = handshake(AuthServer::new(
            FirstReply::Refused(&[MethodKind::PublicKey]),
            &[],
        ))
        .await;

        let key = SecretKeyFile::new(&test_key(2));
        let user = Mutex::new(CannedAnswers::default());
        let error = authenticate(
            &mut handle,
            &public_key_profile(&key),
            "alice",
            "mfa.example:22",
            &AuthPrompter::canned(&user),
        )
        .await
        .expect_err("the server refuses the key");

        assert_eq!(
            error.to_string(),
            "authentication failed for alice (public key)"
        );
        assert!(user.lock().asked().is_empty());
    }

    /// An accepted credential whose account still needs a factor EdgeTerm
    /// cannot run says so, rather than blaming the credential. russh's own
    /// test server cannot set the partial-success flag, so the wording is
    /// checked here rather than over a connection.
    #[test]
    fn an_accepted_credential_awaiting_another_factor_is_not_blamed() {
        let remaining = MethodSet::from(&[MethodKind::Password][..]);

        assert_eq!(
            auth_failure(AuthKind::PublicKey, "alice", true, &remaining).to_string(),
            concat!(
                "the public key was accepted for alice, but the server requires ",
                "another authentication factor and offers only: password"
            )
        );
        assert_eq!(
            auth_failure(AuthKind::PublicKey, "alice", false, &remaining).to_string(),
            "authentication failed for alice (public key)"
        );
        assert_eq!(
            auth_failure(AuthKind::Agent, "alice", false, &remaining).to_string(),
            "no identity in the ssh agent was accepted for alice"
        );
    }

    /// Servers that turn the password itself into a keyboard-interactive
    /// round get the saved password without troubling the user; the code that
    /// follows it is nowhere in the profile, so that one is asked for.
    #[tokio::test]
    async fn a_password_round_is_answered_from_the_profile_but_a_code_is_not() {
        const ROUNDS: &[Round] = &[
            Round {
                instructions: "",
                prompts: &[("Password: ", false)],
                expected: &["hunter2"],
            },
            Round {
                instructions: "",
                prompts: &[("Verification code: ", false)],
                expected: &["424242"],
            },
        ];
        let server = AuthServer::new(
            FirstReply::Refused(&[MethodKind::KeyboardInteractive]),
            ROUNDS,
        )
        .offering(&[MethodKind::KeyboardInteractive]);
        let answers = server.answers.clone();
        let mut handle = handshake(server).await;

        let mut profile = crate::tests::profile(SessionKind::Ssh);
        profile.auth = Some(AuthKind::Password);
        profile.password = Some("hunter2".into());

        let user = Mutex::new(CannedAnswers::new([vec!["424242".to_string()]]));
        authenticate(
            &mut handle,
            &profile,
            "alice",
            "mfa.example:22",
            &AuthPrompter::canned(&user),
        )
        .await
        .expect("password plus code completes the login");

        assert_eq!(
            *answers.lock(),
            vec![
                // The saved password as the first interactive round — the
                // server offers no `password` method to send it to —
                vec!["hunter2".to_string()],
                // and the code, which only the user could supply.
                vec!["424242".to_string()],
            ]
        );
        let user = user.lock();
        assert_eq!(user.asked().len(), 1);
        assert_eq!(user.asked()[0].prompts[0].prompt, "Verification code: ");
    }

    fn password_profile(password: Option<&str>) -> SessionProfile {
        let mut profile = crate::tests::profile(SessionKind::Ssh);
        profile.auth = Some(AuthKind::Password);
        profile.password = password.map(str::to_string);
        profile
    }

    fn password_question() -> Vec<AuthPromptField> {
        vec![AuthPromptField {
            prompt: "Password:".into(),
            echo: false,
        }]
    }

    /// A server that runs only the `password` method gives a profile with no
    /// password nowhere to be asked for one, so EdgeTerm asks (issue #88), and
    /// asks again after a typo the way OpenSSH does.
    #[tokio::test]
    async fn a_password_only_server_gets_the_password_asked_for() {
        let server = AuthServer::new(FirstReply::Refused(&[MethodKind::Password]), &[])
            .offering(&[MethodKind::Password])
            .accepting("hunter2");
        let answers = server.answers.clone();
        let mut handle = handshake(server).await;

        let user = Mutex::new(CannedAnswers::new([
            vec!["hunter3".to_string()],
            vec!["hunter2".to_string()],
        ]));
        authenticate(
            &mut handle,
            &password_profile(None),
            "alice",
            "switch.example:22",
            &AuthPrompter::canned(&user),
        )
        .await
        .expect("the typed password logs in");

        assert_eq!(
            *answers.lock(),
            vec![vec!["hunter3".to_string()], vec!["hunter2".to_string()]],
            "no empty password is sent before the user is asked"
        );
        let user = user.lock();
        assert_eq!(user.asked().len(), 2);
        assert_eq!(user.asked()[0].prompts, password_question());
        assert_eq!(user.asked()[0].instructions, "");
        assert_eq!(
            user.asked()[1].instructions,
            "Permission denied, please try again."
        );
    }

    /// Three refusals end the login, and so does a cancelled prompt.
    #[tokio::test]
    async fn asking_for_a_password_stops_after_three_tries_or_a_cancel() {
        let server = AuthServer::new(FirstReply::Refused(&[MethodKind::Password]), &[])
            .offering(&[MethodKind::Password]);
        let answers = server.answers.clone();
        let mut handle = handshake(server).await;
        let user = Mutex::new(CannedAnswers::new(
            ["a", "b", "c", "d"].map(|answer| vec![answer.to_string()]),
        ));
        let error = authenticate(
            &mut handle,
            &password_profile(None),
            "alice",
            "switch.example:22",
            &AuthPrompter::canned(&user),
        )
        .await
        .expect_err("every password is refused");
        assert_eq!(
            error.to_string(),
            "authentication failed for alice (password)"
        );
        assert_eq!(answers.lock().len(), 3);
        assert_eq!(user.lock().asked().len(), 3);

        let server = AuthServer::new(FirstReply::Refused(&[MethodKind::Password]), &[])
            .offering(&[MethodKind::Password]);
        let answers = server.answers.clone();
        let mut handle = handshake(server).await;
        let user = Mutex::new(CannedAnswers::default());
        let error = authenticate(
            &mut handle,
            &password_profile(None),
            "alice",
            "switch.example:22",
            &AuthPrompter::canned(&user),
        )
        .await
        .expect_err("the user cancelled");
        assert_eq!(error.to_string(), "authentication for alice was cancelled");
        assert!(
            answers.lock().is_empty(),
            "nothing is sent for a cancelled prompt"
        );
    }

    /// A saved password that was rotated elsewhere is refused once and then
    /// asked for, never sent a second time: each refusal counts toward the
    /// account's lockout.
    #[tokio::test]
    async fn a_refused_saved_password_is_asked_for_rather_than_resent() {
        let server = AuthServer::new(FirstReply::Refused(&[MethodKind::Password]), &[])
            .offering(&[MethodKind::Password])
            .accepting("rotated");
        let answers = server.answers.clone();
        let mut handle = handshake(server).await;

        let user = Mutex::new(CannedAnswers::new([vec!["rotated".to_string()]]));
        authenticate(
            &mut handle,
            &password_profile(Some("hunter2")),
            "alice",
            "switch.example:22",
            &AuthPrompter::canned(&user),
        )
        .await
        .expect("the new password logs in");

        assert_eq!(
            *answers.lock(),
            vec![vec!["hunter2".to_string()], vec!["rotated".to_string()]]
        );
        let user = user.lock();
        assert_eq!(user.asked().len(), 1);
        assert_eq!(user.asked()[0].instructions, SAVED_PASSWORD_REJECTED);
    }

    /// The same on a PAM server, which asks for the password again through
    /// keyboard-interactive: that question goes to the user, with the reason
    /// above it, rather than being answered with the password just refused.
    #[tokio::test]
    async fn a_refused_saved_password_is_not_resent_to_keyboard_interactive() {
        const ROUNDS: &[Round] = &[Round {
            instructions: "",
            prompts: &[("Password: ", false)],
            expected: &["rotated"],
        }];
        let server = AuthServer::new(
            FirstReply::Refused(&[MethodKind::Password, MethodKind::KeyboardInteractive]),
            ROUNDS,
        )
        .offering(&[MethodKind::Password, MethodKind::KeyboardInteractive]);
        let answers = server.answers.clone();
        let mut handle = handshake(server).await;

        let user = Mutex::new(CannedAnswers::new([vec!["rotated".to_string()]]));
        authenticate(
            &mut handle,
            &password_profile(Some("hunter2")),
            "alice",
            "pam.example:22",
            &AuthPrompter::canned(&user),
        )
        .await
        .expect("the new password logs in");

        assert_eq!(
            *answers.lock(),
            vec![vec!["hunter2".to_string()], vec!["rotated".to_string()]]
        );
        let user = user.lock();
        assert_eq!(user.asked().len(), 1);
        assert_eq!(user.asked()[0].prompts[0].prompt, "Password: ");
        assert_eq!(user.asked()[0].instructions, SAVED_PASSWORD_REJECTED);
    }

    /// With nothing saved and keyboard-interactive on offer, the server asks
    /// for the password itself, as it does in OpenSSH; EdgeTerm neither sends
    /// an empty password nor asks a second time.
    #[tokio::test]
    async fn with_nothing_saved_a_pam_server_asks_for_the_password_itself() {
        const ROUNDS: &[Round] = &[Round {
            instructions: "",
            prompts: &[("Password: ", false)],
            expected: &["hunter2"],
        }];
        let server = AuthServer::new(FirstReply::Refused(&[MethodKind::Password]), ROUNDS)
            .offering(&[MethodKind::Password, MethodKind::KeyboardInteractive]);
        let answers = server.answers.clone();
        let mut handle = handshake(server).await;

        let user = Mutex::new(CannedAnswers::new([vec!["hunter2".to_string()]]));
        authenticate(
            &mut handle,
            &password_profile(None),
            "alice",
            "pam.example:22",
            &AuthPrompter::canned(&user),
        )
        .await
        .expect("the password typed into the server's round logs in");

        assert_eq!(*answers.lock(), vec![vec!["hunter2".to_string()]]);
        let user = user.lock();
        assert_eq!(user.asked().len(), 1);
        assert_eq!(user.asked()[0].prompts[0].prompt, "Password: ");
        assert_eq!(user.asked()[0].instructions, "");
    }

    #[test]
    fn the_saved_password_answers_only_a_password_question() {
        let hidden = |prompt: &str| Prompt {
            prompt: prompt.to_string(),
            echo: false,
        };
        let mut saved = Some("hunter2".to_string());

        assert_eq!(
            saved_answer(&[hidden("Verification code: ")], &mut saved),
            None
        );
        assert_eq!(
            saved_answer(&[hidden("Password: "), hidden("Code: ")], &mut saved),
            None,
            "a round that asks for more than a password is the user's to answer"
        );
        assert_eq!(
            saved_answer(
                &[Prompt {
                    prompt: "Password: ".into(),
                    echo: true
                }],
                &mut saved
            ),
            None,
            "a question whose answer is echoed is not asking for a secret"
        );

        assert_eq!(
            saved_answer(&[hidden("Password: ")], &mut saved),
            Some("hunter2".to_string())
        );
        assert_eq!(
            saved_answer(&[hidden("Password: ")], &mut saved),
            None,
            "the saved password is offered once; a second refusal is the user's to answer"
        );
    }

    #[tokio::test]
    async fn resolve_username_uses_saved_trimmed_username_without_prompting() {
        let mut profile = crate::tests::profile(SessionKind::Ssh);
        profile.username = Some("  ops  ".into());
        let user = Mutex::new(CannedAnswers::default());

        let username = resolve_username(&profile, "prod.example:22", &AuthPrompter::canned(&user))
            .await
            .expect("uses saved username");

        assert_eq!(username, "ops");
        assert!(user.lock().asked().is_empty());
    }

    #[tokio::test]
    async fn resolve_username_prompts_when_missing_or_blank_and_retries_empty_answer() {
        let mut profile = crate::tests::profile(SessionKind::Ssh);
        profile.username = Some("   ".into());
        let user = Mutex::new(CannedAnswers::new([
            vec!["   ".to_string()],
            vec![" alice ".to_string()],
        ]));

        let username =
            resolve_username(&profile, "switch.example:22", &AuthPrompter::canned(&user))
                .await
                .expect("resolves username from prompt");

        assert_eq!(username, "alice");
        let user = user.lock();
        assert_eq!(user.asked().len(), 2);
        assert_eq!(user.asked()[0].address, "switch.example:22");
        assert_eq!(user.asked()[0].username, "");
        assert_eq!(user.asked()[0].name, "Username Required");
        assert_eq!(user.asked()[0].instructions, "");
        assert_eq!(
            user.asked()[0].prompts,
            [AuthPromptField {
                prompt: "Username:".into(),
                echo: true,
            }]
        );
        assert_eq!(user.asked()[1].instructions, "Username cannot be empty.");
    }

    #[tokio::test]
    async fn resolve_username_reports_cancel() {
        let mut profile = crate::tests::profile(SessionKind::Ssh);
        profile.username = None;
        let user = Mutex::new(CannedAnswers::default());

        let error = resolve_username(&profile, "switch.example:22", &AuthPrompter::canned(&user))
            .await
            .expect_err("cancelling stops login");

        assert_eq!(
            error.to_string(),
            "authentication for switch.example:22 was cancelled"
        );
    }

    // --- SFTP metadata and chmod ---------------------------------------------

    #[derive(Clone, Default)]
    struct MemorySftpServer {
        entries:
            Arc<Mutex<std::collections::HashMap<String, russh_sftp::protocol::FileAttributes>>>,
        links: Arc<Mutex<std::collections::HashMap<String, String>>>,
        setstat_calls: Arc<Mutex<Vec<(String, russh_sftp::protocol::FileAttributes)>>>,
        dir_read: bool,
    }

    impl russh_sftp::server::Handler for MemorySftpServer {
        type Error = russh_sftp::protocol::StatusCode;

        fn unimplemented(&self) -> Self::Error {
            russh_sftp::protocol::StatusCode::OpUnsupported
        }

        async fn realpath(
            &mut self,
            id: u32,
            path: String,
        ) -> std::result::Result<russh_sftp::protocol::Name, Self::Error> {
            Ok(russh_sftp::protocol::Name {
                id,
                files: vec![russh_sftp::protocol::File::dummy(path)],
            })
        }

        async fn opendir(
            &mut self,
            id: u32,
            path: String,
        ) -> std::result::Result<russh_sftp::protocol::Handle, Self::Error> {
            self.dir_read = false;
            Ok(russh_sftp::protocol::Handle { id, handle: path })
        }

        async fn readdir(
            &mut self,
            id: u32,
            handle: String,
        ) -> std::result::Result<russh_sftp::protocol::Name, Self::Error> {
            if self.dir_read {
                return Err(russh_sftp::protocol::StatusCode::Eof);
            }
            self.dir_read = true;
            let prefix = format!("{}/", handle.trim_end_matches('/'));
            let files = self
                .entries
                .lock()
                .iter()
                .filter_map(|(path, attrs)| {
                    let rest = path.strip_prefix(&prefix)?;
                    (!rest.is_empty() && !rest.contains('/'))
                        .then(|| russh_sftp::protocol::File::new(rest, attrs.clone()))
                })
                .collect();
            Ok(russh_sftp::protocol::Name { id, files })
        }

        async fn close(
            &mut self,
            id: u32,
            _handle: String,
        ) -> std::result::Result<russh_sftp::protocol::Status, Self::Error> {
            Ok(russh_sftp::protocol::Status {
                id,
                status_code: russh_sftp::protocol::StatusCode::Ok,
                error_message: "Ok".into(),
                language_tag: "en-US".into(),
            })
        }

        async fn lstat(
            &mut self,
            id: u32,
            path: String,
        ) -> std::result::Result<russh_sftp::protocol::Attrs, Self::Error> {
            let attrs = self
                .entries
                .lock()
                .get(&path)
                .cloned()
                .ok_or(russh_sftp::protocol::StatusCode::NoSuchFile)?;
            Ok(russh_sftp::protocol::Attrs { id, attrs })
        }

        async fn readlink(
            &mut self,
            id: u32,
            path: String,
        ) -> std::result::Result<russh_sftp::protocol::Name, Self::Error> {
            let target = self
                .links
                .lock()
                .get(&path)
                .cloned()
                .ok_or(russh_sftp::protocol::StatusCode::NoSuchFile)?;
            Ok(russh_sftp::protocol::Name {
                id,
                files: vec![russh_sftp::protocol::File::dummy(target)],
            })
        }

        async fn setstat(
            &mut self,
            id: u32,
            path: String,
            attrs: russh_sftp::protocol::FileAttributes,
        ) -> std::result::Result<russh_sftp::protocol::Status, Self::Error> {
            self.setstat_calls
                .lock()
                .push((path.clone(), attrs.clone()));
            let mut entries = self.entries.lock();
            let entry = entries
                .get_mut(&path)
                .ok_or(russh_sftp::protocol::StatusCode::NoSuchFile)?;
            if let Some(perm) = attrs.permissions {
                let file_type = entry.permissions.unwrap_or(0) & !0o7777;
                entry.permissions = Some(file_type | (perm & 0o7777));
            }
            Ok(russh_sftp::protocol::Status {
                id,
                status_code: russh_sftp::protocol::StatusCode::Ok,
                error_message: "Ok".into(),
                language_tag: "en-US".into(),
            })
        }
    }

    #[tokio::test]
    async fn sftp_list_stat_and_set_permissions_preserve_metadata_and_guard_symlinks() {
        use russh_sftp::client::SftpSession;
        use russh_sftp::protocol::FileAttributes;

        let server = MemorySftpServer::default();
        {
            let mut entries = server.entries.lock();
            entries.insert(
                "/".into(),
                FileAttributes {
                    size: Some(4096),
                    uid: Some(0),
                    gid: Some(0),
                    permissions: Some(0o040755),
                    atime: Some(1_700_000_000),
                    mtime: Some(1_700_000_100),
                    ..Default::default()
                },
            );
            entries.insert(
                "/srv/run.sh".into(),
                FileAttributes {
                    size: Some(512),
                    uid: Some(1000),
                    gid: Some(1001),
                    permissions: Some(0o100640),
                    atime: Some(1_700_001_000),
                    mtime: Some(1_700_002_000),
                    ..Default::default()
                },
            );
            entries.insert(
                "/srv/current".into(),
                FileAttributes {
                    size: Some(15),
                    uid: Some(1000),
                    gid: Some(1001),
                    permissions: Some(0o120777),
                    atime: Some(1_700_003_000),
                    mtime: Some(1_700_003_500),
                    ..Default::default()
                },
            );
            entries.insert(
                "/srv/control.sock".into(),
                FileAttributes {
                    size: Some(0),
                    uid: Some(0),
                    gid: Some(0),
                    permissions: Some(0o140600),
                    atime: Some(1_700_004_000),
                    mtime: Some(1_700_004_000),
                    ..Default::default()
                },
            );
        }
        server
            .links
            .lock()
            .insert("/srv/current".into(), "releases/2026-12".into());

        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let server_state = server.clone();
        tokio::spawn(async move {
            russh_sftp::server::run(server_io, server_state).await;
        });
        let session = Arc::new(SftpSession::new(client_io).await.expect("sftp init"));

        let SftpResponse::Listing(listing) = run_sftp(
            session.clone(),
            SftpRequest::List {
                path: "/srv".into(),
            },
        )
        .await
        .expect("list /srv") else {
            panic!("expected listing");
        };
        let run_entry = listing
            .entries
            .iter()
            .find(|e| e.name == "run.sh")
            .expect("run.sh listed");
        assert!(!run_entry.is_symlink);
        assert_eq!(run_entry.owner.as_deref(), Some("1000"));
        assert_eq!(run_entry.group.as_deref(), Some("1001"));
        let link_entry = listing
            .entries
            .iter()
            .find(|e| e.name == "current")
            .expect("current listed");
        assert!(link_entry.is_symlink);
        let sock_entry = listing
            .entries
            .iter()
            .find(|e| e.name == "control.sock")
            .expect("socket listed");
        assert!(!sock_entry.is_symlink);

        let SftpResponse::Properties(link_props) = run_sftp(
            session.clone(),
            SftpRequest::Stat {
                path: "/srv/current".into(),
            },
        )
        .await
        .expect("stat symlink") else {
            panic!("expected properties");
        };
        assert_eq!(link_props.name, "current");
        assert!(link_props.is_symlink);
        assert_eq!(link_props.link_target.as_deref(), Some("releases/2026-12"));
        assert_eq!(link_props.owner.as_deref(), Some("1000"));
        assert_eq!(link_props.group.as_deref(), Some("1001"));

        let SftpResponse::Properties(root_props) =
            run_sftp(session.clone(), SftpRequest::Stat { path: "/".into() })
                .await
                .expect("stat /")
        else {
            panic!("expected root properties");
        };
        assert_eq!(root_props.name, "/");
        assert!(root_props.is_dir);

        let symlink_err = run_sftp(
            session.clone(),
            SftpRequest::SetPermissions {
                path: "/srv/current".into(),
                mode: 0o755,
            },
        )
        .await
        .expect_err("refuse chmod on symlink");
        assert!(symlink_err.to_string().contains("symbolic link"));
        assert!(
            server.setstat_calls.lock().is_empty(),
            "setstat must not be sent for symbolic links"
        );

        let invalid_err = run_sftp(
            session.clone(),
            SftpRequest::SetPermissions {
                path: "/srv/run.sh".into(),
                mode: 0o100755,
            },
        )
        .await
        .expect_err("refuse file-type bits");
        assert!(invalid_err.to_string().contains("invalid permission mode"));

        run_sftp(
            session.clone(),
            SftpRequest::SetPermissions {
                path: "/srv/run.sh".into(),
                mode: 0o4755,
            },
        )
        .await
        .expect("setstat 04755");
        {
            let calls = server.setstat_calls.lock();
            assert_eq!(calls.len(), 1);
            let (sent_path, sent_attrs) = &calls[0];
            assert_eq!(sent_path, "/srv/run.sh");
            assert_eq!(sent_attrs.permissions, Some(0o4755));
            assert_eq!(sent_attrs.size, None);
            assert_eq!(sent_attrs.uid, None);
            assert_eq!(sent_attrs.gid, None);
            assert_eq!(sent_attrs.atime, None);
            assert_eq!(sent_attrs.mtime, None);
        }

        let SftpResponse::Properties(updated) = run_sftp(
            session,
            SftpRequest::Stat {
                path: "/srv/run.sh".into(),
            },
        )
        .await
        .expect("stat updated file") else {
            panic!("expected updated properties");
        };
        assert_eq!(updated.permissions, Some(0o104755));
        assert_eq!(updated.accessed, Some(1_700_001_000));
        assert_eq!(updated.modified, Some(1_700_002_000));
    }

    const ECDSA_P521_TEST_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\n\
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAArAAAABNlY2RzYS\n\
1zaGEyLW5pc3RwNTIxAAAACG5pc3RwNTIxAAAAhQQAie7cosroOvIYqr0CJ973Gp+HgI/B\n\
yoH4b05TlnnGpjD1D0MMVxoWUUhqjNFiSahtGql7HXyiyheRmwmQ10Na3uIBvstlQxrDzM\n\
ZdJ9KW0WC+I5J3RNXrKZ8GXhJK1YUHdAs5hD/i6d/axBkz9/6wYaDTvNl+/DNDqaB3QnNE\n\
1I3914IAAAEI7sDAGe7AwBkAAAATZWNkc2Etc2hhMi1uaXN0cDUyMQAAAAhuaXN0cDUyMQ\n\
AAAIUEAInu3KLK6DryGKq9Aife9xqfh4CPwcqB+G9OU5Z5xqYw9Q9DDFcaFlFIaozRYkmo\n\
bRqpex18osoXkZsJkNdDWt7iAb7LZUMaw8zGXSfSltFgviOSd0TV6ymfBl4SStWFB3QLOY\n\
Q/4unf2sQZM/f+sGGg07zZfvwzQ6mgd0JzRNSN/deCAAAAQgHvCNgB7OxKbaXNVzuNzn+9\n\
NYbQRVE/Ppx8y+RjNAdi98z3s7SDcrpztDcQfieXKACwF7RrZZc3CL5GcWQkWShaeQAAAA\n\
l0ZXN0LXA1MjEB\n\
-----END OPENSSH PRIVATE KEY-----\n";

    fn put_ssh_string(buf: &mut Vec<u8>, data: &[u8]) {
        buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
        buf.extend_from_slice(data);
    }

    fn put_ssh_mpint(buf: &mut Vec<u8>, bytes: &[u8]) {
        let first_non_zero = bytes.iter().position(|&b| b != 0);
        let Some(idx) = first_non_zero else {
            buf.extend_from_slice(&0_u32.to_be_bytes());
            return;
        };
        let trimmed = &bytes[idx..];
        if trimmed[0] & 0x80 != 0 {
            buf.extend_from_slice(&((trimmed.len() + 1) as u32).to_be_bytes());
            buf.push(0);
        } else {
            buf.extend_from_slice(&(trimmed.len() as u32).to_be_bytes());
        }
        buf.extend_from_slice(trimmed);
    }

    fn frame_plain_ssh_packet(payload: &[u8]) -> Vec<u8> {
        // Unencrypted SSH binary packet (8-byte block alignment, >= 4 bytes padding).
        let unpadded = 1 + payload.len();
        let mut pad_len = 8 - ((4 + unpadded) % 8);
        if pad_len < 4 {
            pad_len += 8;
        }
        let packet_len = (unpadded + pad_len) as u32;
        let mut frame = Vec::with_capacity(4 + packet_len as usize);
        frame.extend_from_slice(&packet_len.to_be_bytes());
        frame.push(pad_len as u8);
        frame.extend_from_slice(payload);
        frame.resize(4 + packet_len as usize, 0);
        frame
    }

    async fn read_ssh_ident<R: tokio::io::AsyncRead + Unpin>(stream: &mut R) -> Vec<u8> {
        use tokio::io::AsyncReadExt as _;
        let mut line = Vec::new();
        let mut byte = [0_u8; 1];
        loop {
            stream.read_exact(&mut byte).await.expect("read ident byte");
            line.push(byte[0]);
            if line.ends_with(b"\r\n") {
                line.truncate(line.len() - 2);
                return line;
            }
        }
    }

    async fn read_plain_ssh_packet<R: tokio::io::AsyncRead + Unpin>(stream: &mut R) -> Vec<u8> {
        use tokio::io::AsyncReadExt as _;
        let mut len_buf = [0_u8; 4];
        stream
            .read_exact(&mut len_buf)
            .await
            .expect("read packet length");
        let packet_len = u32::from_be_bytes(len_buf) as usize;
        let mut body = vec![0_u8; packet_len];
        stream
            .read_exact(&mut body)
            .await
            .expect("read packet body");
        let pad_len = body[0] as usize;
        body[1..packet_len - pad_len].to_vec()
    }

    /// Regression test for issue #143 (Huawei S5735 VRP SSH stack):
    /// 1. `SSH-2.0--` version banner.
    /// 2. `SSH_MSG_KEXINIT` containing trailing/consecutive commas, trailing
    ///    NUL in `name-list`s, and GBK bytes in `languages`.
    /// 3. `ecdsa-sha2-nistp521` host-key signature whose `(r, s)` `mpint`
    ///    scalars carry redundant leading `0x00` padding bytes.
    #[tokio::test]
    async fn huawei_s5735_quirky_kexinit_and_zero_padded_ecdsa_p521_connects() {
        use tokio::io::AsyncWriteExt as _;

        let (client_stream, mut stream) = tokio::io::duplex(64 * 1024);
        let host_key =
            PrivateKey::from_openssh(ECDSA_P521_TEST_KEY).expect("parse test ECDSA P-521 key");

        let server_task = tokio::spawn(async move {
            let server_id = b"SSH-2.0--";
            stream.write_all(b"SSH-2.0--\r\n").await.expect("write id");
            let client_id = read_ssh_ident(&mut stream).await;

            let client_kex_init = read_plain_ssh_packet(&mut stream).await;
            assert_eq!(client_kex_init.first(), Some(&20));

            let (gbk_lang, _, _) = encoding_rs::GBK.encode("中文");
            let mut server_kex_init = Vec::new();
            server_kex_init.push(20); // SSH_MSG_KEXINIT
            server_kex_init.extend_from_slice(&[0x42; 16]); // cookie
                                                            // Huawei VRP quirks: trailing commas, consecutive commas, trailing NUL, GBK language tag.
            put_ssh_string(
                &mut server_kex_init,
                b"curve25519-sha256,diffie-hellman-group14-sha1,",
            );
            put_ssh_string(&mut server_kex_init, b"ecdsa-sha2-nistp521,ssh-rsa,");
            put_ssh_string(&mut server_kex_init, b"aes128-ctr,,aes256-ctr,");
            put_ssh_string(&mut server_kex_init, b"aes128-ctr,,aes256-ctr,");
            put_ssh_string(&mut server_kex_init, b"hmac-sha2-256,hmac-sha1,\0");
            put_ssh_string(&mut server_kex_init, b"hmac-sha2-256,hmac-sha1,\0");
            put_ssh_string(&mut server_kex_init, b"none,");
            put_ssh_string(&mut server_kex_init, b"none,");
            put_ssh_string(&mut server_kex_init, &gbk_lang);
            put_ssh_string(&mut server_kex_init, &gbk_lang);
            server_kex_init.push(0); // first_kex_packet_follows = false
            server_kex_init.extend_from_slice(&0_u32.to_be_bytes());

            stream
                .write_all(&frame_plain_ssh_packet(&server_kex_init))
                .await
                .expect("write server KEXINIT");

            let ecdh_init = read_plain_ssh_packet(&mut stream).await;
            assert_eq!(ecdh_init.first(), Some(&30)); // SSH_MSG_KEX_ECDH_INIT
            let q_c_len = u32::from_be_bytes(ecdh_init[1..5].try_into().unwrap()) as usize;
            let client_ephemeral = &ecdh_init[5..5 + q_c_len];

            let rng = ring::rand::SystemRandom::new();
            let server_priv =
                ring::agreement::EphemeralPrivateKey::generate(&ring::agreement::X25519, &rng)
                    .expect("generate X25519 key");
            let server_pub = server_priv.compute_public_key().expect("X25519 pubkey");
            let peer_pub =
                ring::agreement::UnparsedPublicKey::new(&ring::agreement::X25519, client_ephemeral);
            let shared_secret = ring::agreement::agree_ephemeral(server_priv, &peer_pub, |k| {
                let mut out = [0_u8; 32];
                out.copy_from_slice(k);
                out
            })
            .expect("X25519 agreement");

            let host_key_blob = host_key.public_key().to_bytes().expect("host pubkey blob");
            let mut h_input = Vec::new();
            put_ssh_string(&mut h_input, &client_id);
            put_ssh_string(&mut h_input, server_id);
            put_ssh_string(&mut h_input, &client_kex_init);
            put_ssh_string(&mut h_input, &server_kex_init);
            put_ssh_string(&mut h_input, &host_key_blob);
            put_ssh_string(&mut h_input, client_ephemeral);
            put_ssh_string(&mut h_input, server_pub.as_ref());
            put_ssh_mpint(&mut h_input, &shared_secret);
            let exchange_hash = ring::digest::digest(&ring::digest::SHA256, &h_input);

            let canonical_sig = russh::keys::signature::Signer::try_sign(
                host_key.key_data(),
                exchange_hash.as_ref(),
            )
            .expect("sign exchange hash");
            let sig_inner = canonical_sig.as_bytes();
            let r_len = u32::from_be_bytes(sig_inner[0..4].try_into().unwrap()) as usize;
            let r_bytes = &sig_inner[4..4 + r_len];
            let s_off = 4 + r_len;
            let s_len =
                u32::from_be_bytes(sig_inner[s_off..s_off + 4].try_into().unwrap()) as usize;
            let s_bytes = &sig_inner[s_off + 4..s_off + 4 + s_len];

            // Prepend extra leading 0x00 bytes to both r and s mpints to match
            // Huawei VRP's non-canonical fixed-width P-521 scalar encoding.
            let mut non_canonical_rs = Vec::new();
            let mut padded_r = vec![0_u8, 0_u8];
            padded_r.extend_from_slice(r_bytes);
            let mut padded_s = vec![0_u8];
            padded_s.extend_from_slice(s_bytes);
            put_ssh_string(&mut non_canonical_rs, &padded_r);
            put_ssh_string(&mut non_canonical_rs, &padded_s);

            let mut sig_blob = Vec::new();
            put_ssh_string(&mut sig_blob, b"ecdsa-sha2-nistp521");
            put_ssh_string(&mut sig_blob, &non_canonical_rs);

            let mut reply = Vec::new();
            reply.push(31); // SSH_MSG_KEX_ECDH_REPLY
            put_ssh_string(&mut reply, &host_key_blob);
            put_ssh_string(&mut reply, server_pub.as_ref());
            put_ssh_string(&mut reply, &sig_blob);
            stream
                .write_all(&frame_plain_ssh_packet(&reply))
                .await
                .expect("write KEX_ECDH_REPLY");

            stream
                .write_all(&frame_plain_ssh_packet(&[21])) // SSH_MSG_NEWKEYS
                .await
                .expect("write NEWKEYS");

            let client_newkeys = read_plain_ssh_packet(&mut stream).await;
            assert_eq!(client_newkeys, vec![21]);
            // Keep the socket alive briefly until the client finishes handshake.
            let mut drain = [0_u8; 64];
            let _ = tokio::time::timeout(
                Duration::from_millis(200),
                tokio::io::AsyncReadExt::read(&mut stream, &mut drain),
            )
            .await;
        });

        let known_hosts = KnownHosts::new();
        let handle = client::connect_stream(
            Arc::new(client_config()),
            client_stream,
            Client {
                host: "10.131.1.253".into(),
                port: 22,
                known_hosts: Some(known_hosts.path().to_path_buf()),
                disconnect_message: Arc::new(Mutex::new(None)),
            },
        )
        .await
        .expect("Huawei S5735 handshake succeeds");
        drop(handle);
        server_task.await.expect("mock Huawei server task");

        let recorded = known_hosts.read();
        assert!(
            recorded.contains("10.131.1.253 ecdsa-sha2-nistp521 "),
            "expected recorded P-521 host key, got: {recorded}"
        );
    }

    /// Regression test for issue #143: when a switch rejects a connection
    /// before or during KEX with a GBK-encoded `SSH_MSG_DISCONNECT` reason,
    /// EdgeTerm decodes the GBK message and surfaces it instead of failing
    /// with `SshEncoding: character encoding invalid`.
    #[tokio::test]
    async fn gbk_pre_auth_disconnect_reports_decoded_reason() {
        use tokio::io::AsyncWriteExt as _;

        let (client_stream, mut stream) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            stream.write_all(b"SSH-2.0--\r\n").await.expect("write id");
            let _ = read_ssh_ident(&mut stream).await;
            let _ = read_plain_ssh_packet(&mut stream).await; // client KEXINIT

            let (gbk_reason, _, _) = encoding_rs::GBK.encode("超过最大连接数");
            let mut disconnect = Vec::new();
            disconnect.push(1); // SSH_MSG_DISCONNECT
            disconnect.extend_from_slice(&2_u32.to_be_bytes()); // SSH_DISCONNECT_PROTOCOL_ERROR
            put_ssh_string(&mut disconnect, &gbk_reason);
            put_ssh_string(&mut disconnect, b"zh-CN");
            stream
                .write_all(&frame_plain_ssh_packet(&disconnect))
                .await
                .expect("write GBK SSH_MSG_DISCONNECT");
        });

        let known_hosts = KnownHosts::new();
        let disconnect_message = Arc::new(Mutex::new(None));
        let connected = client::connect_stream(
            Arc::new(client_config()),
            client_stream,
            Client {
                host: "10.131.1.253".into(),
                port: 22,
                known_hosts: Some(known_hosts.path().to_path_buf()),
                disconnect_message: disconnect_message.clone(),
            },
        )
        .await;
        let err =
            match map_handshake_outcome("10.131.1.253", 22, None, &disconnect_message, connected) {
                Ok(_) => panic!("expected disconnect error"),
                Err(err) => err,
            };
        server_task.await.expect("mock disconnect server task");

        assert!(
            err.0 == "cannot reach 10.131.1.253:22: server disconnected: 超过最大连接数",
            "expected decoded GBK disconnect reason, got: {}",
            err.0
        );
    }
}
