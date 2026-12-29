use std::borrow::Cow;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use parking_lot::Mutex;
use ring::hmac::{HMAC_SHA1_FOR_LEGACY_USE_ONLY, Key as HmacKey, verify as verify_hmac};
use russh::client::{
    self, AuthResult, GexParams, Handle, KeyboardInteractiveAuthResponse, Msg, Prompt,
};
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::known_hosts::learn_known_hosts_path;
use russh::keys::{Algorithm, HashAlg, PrivateKeyWithHashAlg, PublicKey};
use russh::{
    AlgorithmKind, Channel, ChannelMsg, MethodKind, MethodSet, Preferred, cipher, kex, mac,
};
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{OpenFlags, StatusCode};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc::Receiver;
use tokio_util::sync::CancellationToken;

use super::auth::{AuthPrompter, Challenge};
use super::recording::Recorder;
use super::transfer::{
    CancelFlag, LocalCommit, ProgressReporter, ensure_local_directory, is_remote_filesystem_root,
    plan_local_upload, remote_backup_target, remote_temporary_target, safe_local_child,
    temporary_target, validate_local_file_target,
};
use super::{
    EventSink, OutputPump, ProgressSink, SessionCommand, SftpRequest, SftpResponse,
    TransferProgress, emit_state, join_remote, locale, sort_entries, spawn_detached,
};
use crate::error::{AppError, Result};
use crate::model::{
    AuthKind, AuthPromptField, DirListing, FileEntry, HostKeyChange, SessionProfile,
};

const TRANSFER_PROGRESS_INTERVAL: Duration = Duration::from_millis(50);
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

/// The legacy algorithm set a profile opts into (`legacy_compat`, issue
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

/// Bound on one hop's whole SSH handshake. A device that stops responding
/// mid-negotiation — half-broken strict-kex, a stalled key exchange — would
/// otherwise hang the connect forever. 120s matches OpenSSH's `LoginGraceTime`
/// and accommodates devices whose slow CPU needs tens of seconds for a
/// 2048-bit exchange; anything longer is a dead path.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(120);
/// Upper bound for one authentication reply after the transport is encrypted.
/// Keyboard-interactive user input has its own longer prompt timeout.
const AUTH_REPLY_TIMEOUT: Duration = Duration::from_secs(120);
/// Upper bound for opening and being accepted onto one session/tunnel channel.
const CHANNEL_OPEN_TIMEOUT: Duration = Duration::from_secs(60);
const CHANNEL_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const CHANNEL_WRITE_TIMEOUT: Duration = Duration::from_secs(30);

/// The transport settings every hop, jump host or target, connects with. The
/// legacy algorithm set and the lenient host key decoding are one per-profile
/// opt-in; without it the session speaks only modern SSH.
fn client_config(profile: &SessionProfile) -> client::Config {
    let gex = GexParams::default();
    let legacy = profile.legacy_compat;
    let mut config = client::Config::default();
    config.inactivity_timeout = None;
    config.keepalive_interval = Some(Duration::from_secs(30));
    config.keepalive_max = 3;
    config.nodelay = true;
    config.preferred = Preferred {
        kex: Cow::Owned(if legacy {
            [KEX_ORDER, LEGACY_KEX, KEX_EXTENSIONS].concat()
        } else {
            [KEX_ORDER, KEX_EXTENSIONS].concat()
        }),
        cipher: Cow::Owned(if legacy {
            [CIPHER_ORDER, LEGACY_CIPHERS].concat()
        } else {
            CIPHER_ORDER.to_vec()
        }),
        mac: Cow::Owned(if legacy {
            [MAC_ORDER, LEGACY_MACS].concat()
        } else {
            MAC_ORDER.to_vec()
        }),
        // The SHA-1 `ssh-rsa` host key signature rides with the legacy
        // opt-in too: russh's list already ends in it, and a device that
        // offers nothing newer has no business being contacted strictly.
        key: Cow::Owned(if legacy {
            Preferred::DEFAULT.key.as_ref().to_vec()
        } else {
            Preferred::DEFAULT
                .key
                .iter()
                .filter(|algorithm| **algorithm != Algorithm::Rsa { hash: None })
                .cloned()
                .collect()
        }),
        ..Preferred::DEFAULT
    };
    // The old-firmware mpint padding workaround rides with the same
    // opt-in: see `session::ssh`.
    config.lenient_host_key_encoding = legacy;
    // `new` only fails on a group-size ordering russh itself rejects; the
    // defaults it ships satisfy it today. Should a future russh lower that
    // floor, fall back to its own parameters rather than abort the
    // process on a value we did not invent.
    config.gex = GexParams::new(
        GEX_MIN_GROUP_BITS,
        gex.preferred_group_size(),
        gex.max_group_size(),
    )
    .unwrap_or(gex);
    config
}

/// russh's report of a failed negotiation lists our algorithms before the
/// server's: a wall of names in which the part the user needs, what the
/// server offers, comes last. The message flips that and names what the
/// server offered — and, when the offer is exactly what the legacy opt-in
/// covers, says so, since a mismatched algorithm list is the one handshake
/// failure a user can act on from the dialog.
///
/// The same goes for a host key old firmware padded in violation of RFC 4251:
/// russh reports only "`mpint` encoding invalid", which names neither the
/// cause nor the opt-in that accepts it.
fn handshake_failure(e: &russh::Error, legacy_compat: bool) -> String {
    let padded_key = matches!(
        e,
        russh::Error::SshKey(russh::keys::ssh_key::Error::Encoding(
            russh::keys::ssh_key::encoding::Error::MpintEncoding
        ))
    );
    if padded_key && !legacy_compat {
        return "the device's host key uses a non-standard `mpint` encoding \
                (RFC 4251) — tick \"Legacy device compatibility\" on the \
                session's SSH settings"
            .to_string();
    }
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
    // Would the legacy opt-in have covered the server's offer? Only a kind
    // the opt-in actually extends counts — compression is out of its scope.
    let legacy_covers = !legacy_compat
        && match kind {
            AlgorithmKind::Kex => theirs
                .iter()
                .any(|name| LEGACY_KEX.iter().any(|n| name.as_str() == n.as_ref())),
            AlgorithmKind::Key => theirs.iter().any(|name| name == "ssh-rsa"),
            AlgorithmKind::Cipher => theirs
                .iter()
                .any(|name| LEGACY_CIPHERS.iter().any(|n| name.as_str() == n.as_ref())),
            AlgorithmKind::Mac => theirs
                .iter()
                .any(|name| LEGACY_MACS.iter().any(|n| name.as_str() == n.as_ref())),
            AlgorithmKind::Compression => false,
        };
    let hint = if legacy_covers {
        "; the device speaks only algorithms behind the legacy opt-in — tick \
         \"Legacy device compatibility\" on the session's SSH settings"
    } else {
        ""
    };
    format!(
        "no {what} in common with the server, which offers only: {}{hint}",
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
}

/// Why the handshake failed. Carrying the host key verdict out of the russh
/// handler lets `connect` report a refused key to the user instead of
/// surfacing russh's terse "Unknown server key".
#[derive(Debug)]
enum HandshakeError {
    Ssh(russh::Error),
    /// `known_hosts` line `line` records a different key of the same
    /// algorithm for this host, so the connection was refused.
    HostKeyChanged {
        known_hosts: PathBuf,
        line: usize,
        key: Box<PublicKey>,
    },
    /// `known_hosts` could not be read, or the entry for this host could not
    /// be parsed, so there is nothing to compare the presented key against.
    Unverifiable(String),
    /// The key of a host seen for the first time could not be written to
    /// `known_hosts`; continuing would accept any key again next time.
    Unrecorded(String),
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
        server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        // Certificates are checked against the CA lines as certificates;
        // unknown hosts are recorded by their leaf public key.
        match self.known_hosts.clone().or_else(known_hosts_file) {
            Some(path) => {
                verify_host_identity(&self.host, self.port, server_public_key, &path).map(|()| true)
            }
            None => Err(HandshakeError::Unverifiable(
                "cannot locate ~/.ssh/known_hosts: no home directory".to_string(),
            )),
        }
    }
}

fn known_hosts_file() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".ssh").join("known_hosts"))
}

/// Apply the accept-new policy against the entries in `known_hosts`.
///
/// Every outcome that leaves the presented key unchecked or unrecorded is a
/// failure: treating a damaged `known_hosts` as "unknown host" would let a
/// file nobody can read quietly turn the policy off, and a key that could not
/// be written is accepted again without a word on the next connection.
#[cfg(test)]
fn verify_host_key(
    host: &str,
    port: u16,
    key: &PublicKey,
    known_hosts: &Path,
) -> std::result::Result<(), HandshakeError> {
    verify_host_identity(
        host,
        port,
        &russh::keys::PublicKeyOrCertificate::PublicKey {
            key: key.clone(),
            hash_alg: None,
        },
        known_hosts,
    )
}

/// Applies the recorded plain keys and certificate authorities to the identity
/// the server actually presented. In particular, a valid host certificate is
/// not reduced to its leaf key before the CA check.
fn verify_host_identity(
    host: &str,
    port: u16,
    presented: &russh::keys::PublicKeyOrCertificate,
    known_hosts: &Path,
) -> std::result::Result<(), HandshakeError> {
    // Serialise check-then-learn within this process. Without it, two tabs
    // opened together could both read "unknown" and append different keys.
    let _guard = KNOWN_HOSTS_LOCK.lock();
    let entries = read_known_host_entries(host, port, known_hosts).map_err(|error| {
        let detail = format!(
            "{} cannot be read or parsed: {error}",
            known_hosts.display()
        );
        match error {
            KnownHostReadError::Unverifiable(_) => HandshakeError::Unverifiable(detail),
            KnownHostReadError::Unrecorded(_) => HandshakeError::Unrecorded(detail),
        }
    })?;
    let key = presented.public_key();
    let certificate = presented.certificate();

    // A revocation is never overridden by another matching CA or pin.
    let revoked = entries.iter().any(|entry| {
        entry.marker == HostMarker::Revoked
            && (entry.key == key
                || certificate.is_some_and(|cert| {
                    PublicKey::new(cert.signature_key().clone(), "") == entry.key
                }))
    });
    if revoked {
        return Err(HandshakeError::Unverifiable(format!(
            "the key presented by {host}:{port} is revoked in {}",
            known_hosts.display()
        )));
    }

    let plain: Vec<&KnownHostEntry> = entries
        .iter()
        .filter(|entry| entry.marker == HostMarker::Plain)
        .collect();

    // An explicitly pinned leaf key remains valid even when a CA line also
    // exists, but only an exact match accepts. Several records may coexist:
    // one stale key must not hide another key that matches.
    if plain.iter().any(|entry| entry.key == key) {
        return Ok(());
    }

    if let Some(cert) = certificate {
        let authorities: Vec<&KnownHostEntry> = entries
            .iter()
            .filter(|entry| entry.marker == HostMarker::CertAuthority)
            .collect();
        if !authorities.is_empty() && host_certificate_applies(host, cert) {
            // validate() checks signature/time, and the caller checks the
            // principal. It deliberately leaves critical options to the
            // application: refusing every non-empty set is safer than
            // silently ignoring a restriction this client does not enforce.
            if !cert.critical_options().is_empty() {
                return Err(HandshakeError::Unverifiable(format!(
                    "the host certificate for {host}:{port} has critical options EdgeTerm does not enforce"
                )));
            }
            let fingerprints: Vec<HashAlgFingerprint> = authorities
                .iter()
                .map(|entry| entry.key.fingerprint(HashAlg::Sha256))
                .collect();
            if cert.validate(&fingerprints).is_ok() {
                return Ok(());
            }
        }
    }

    let changed = plain
        .iter()
        .find(|entry| entry.key.algorithm() == key.algorithm());
    if let Some(entry) = changed {
        return Err(HandshakeError::HostKeyChanged {
            known_hosts: known_hosts.to_path_buf(),
            line: entry.line,
            key: Box::new(key),
        });
    }

    let has_authority = entries
        .iter()
        .any(|entry| entry.marker == HostMarker::CertAuthority);
    if has_authority {
        return Err(HandshakeError::Unverifiable(format!(
            "{} has a certificate-authority entry for {host}:{port}, but the presented \
             certificate was not valid for this host",
            known_hosts.display()
        )));
    }

    // No usable record for this host: accept-new records the key, but only
    // after every applicable line was parsed successfully.
    learn_known_hosts_path(host, port, &key, known_hosts).map_err(|error| {
        HandshakeError::Unrecorded(format!(
            "{} cannot be written: {error}",
            known_hosts.display()
        ))
    })
}

type HashAlgFingerprint = russh::keys::ssh_key::Fingerprint;

fn host_certificate_applies(host: &str, cert: &russh::keys::ssh_key::Certificate) -> bool {
    if cert.cert_type() != russh::keys::ssh_key::certificate::CertType::Host {
        return false;
    }
    // known_hosts spells a non-default endpoint `[host]:port`, while a host
    // certificate's principal names only the host.
    let principal_host = host
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("]:"))
        .map(|(name, _)| name)
        .unwrap_or(host);
    let principals = cert.valid_principals();
    principals.is_empty()
        || principals
            .iter()
            .any(|principal| principal.eq_ignore_ascii_case(principal_host))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostMarker {
    Plain,
    CertAuthority,
    Revoked,
}

#[derive(Debug, Clone)]
struct KnownHostEntry {
    line: usize,
    patterns: String,
    key: PublicKey,
    marker: HostMarker,
}

static KNOWN_HOSTS_LOCK: Mutex<()> = Mutex::new(());

/// Reads every line that applies to `host`. Parsing is deliberately strict:
/// a malformed applicable line disables the policy instead of disappearing
/// behind the word splitting of the SSH library.
#[derive(Debug)]
enum KnownHostReadError {
    Unverifiable(String),
    Unrecorded(String),
}

impl std::fmt::Display for KnownHostReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unverifiable(message) | Self::Unrecorded(message) => f.write_str(message),
        }
    }
}

fn read_known_host_entries(
    host: &str,
    port: u16,
    path: &Path,
) -> std::result::Result<Vec<KnownHostEntry>, KnownHostReadError> {
    if let Some(parent) = path.parent()
        && parent.exists()
        && !parent.is_dir()
    {
        // The file cannot be created because its .ssh parent is missing or is
        // not a directory: this is a recording failure, not a damaged file.
        return Err(KnownHostReadError::Unrecorded(format!(
            "{} is not a directory",
            parent.display()
        )));
    }
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(KnownHostReadError::Unverifiable(error.to_string())),
    };
    let host = known_host_name(host, port);
    let mut entries = Vec::new();
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line_number = index + 1;
        let line = line.map_err(|error| {
            KnownHostReadError::Unverifiable(format!("line {line_number}: {error}"))
        })?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = trimmed.split_whitespace().collect();
        if fields.first().is_some_and(|field| {
            field.starts_with('@') && !matches!(*field, "@cert-authority" | "@revoked")
        }) {
            return Err(KnownHostReadError::Unverifiable(format!(
                "line {line_number} uses an unsupported known_hosts marker"
            )));
        }
        let (marker, patterns, algorithm, encoded) = match fields.as_slice() {
            [marker, patterns, algorithm, encoded, ..]
                if *marker == "@cert-authority" || *marker == "@revoked" =>
            {
                let marker = if *marker == "@cert-authority" {
                    HostMarker::CertAuthority
                } else {
                    HostMarker::Revoked
                };
                (marker, *patterns, *algorithm, *encoded)
            }
            [patterns, algorithm, encoded, ..] => {
                (HostMarker::Plain, *patterns, *algorithm, *encoded)
            }
            _ => {
                let patterns = fields.first().copied().unwrap_or("");
                if host_patterns_match(patterns, &host) {
                    return Err(KnownHostReadError::Unverifiable(format!(
                        "line {line_number} for {host} is incomplete; fix or remove it"
                    )));
                }
                continue;
            }
        };
        if !host_patterns_match(patterns, &host) {
            continue;
        }
        if algorithm.starts_with("ssh-") || algorithm.contains("-cert-v01@") {
            // The algorithm field is checked by from_openssh as part of the
            // complete public-key line below.
        }
        let openssh = format!("{algorithm} {encoded}");
        let key = PublicKey::from_openssh(&openssh).map_err(|error| {
            KnownHostReadError::Unverifiable(format!(
                "line {line_number} for {host} has an invalid key: {error}"
            ))
        })?;
        entries.push(KnownHostEntry {
            line: line_number,
            patterns: patterns.to_string(),
            key,
            marker,
        });
    }
    Ok(entries)
}

fn known_host_name(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_ascii_lowercase()
    } else {
        format!("[{}]:{port}", host.to_ascii_lowercase())
    }
}

/// OpenSSH comma-separated patterns. A leading `!` negates; hashed entries use
/// the HMAC-SHA1 format emitted by `ssh-keygen -H`.
fn host_patterns_match(patterns: &str, host: &str) -> bool {
    let mut matched = false;
    for pattern in patterns.split(',').filter(|pattern| !pattern.is_empty()) {
        if let Some(negated) = pattern.strip_prefix('!') {
            if host_pattern_matches(negated, host) {
                return false;
            }
        } else if host_pattern_matches(pattern, host) {
            matched = true;
        }
    }
    matched
}

fn host_pattern_matches(pattern: &str, host: &str) -> bool {
    if pattern.starts_with('|') {
        let Some(hashed) = pattern.strip_prefix("|1|") else {
            // An unsupported or malformed hash cannot be proven unrelated to
            // this host, so the caller treats it as applicable and refuses.
            return true;
        };
        let mut parts = hashed.split('|');
        let (Some(salt), Some(hash), None) = (parts.next(), parts.next(), parts.next()) else {
            return true;
        };
        let (Ok(salt), Ok(expected)) = (B64.decode(salt), B64.decode(hash)) else {
            return true;
        };
        let key = HmacKey::new(HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
        return verify_hmac(&key, host.as_bytes(), &expected).is_ok();
    }
    glob_host_pattern(
        &pattern.to_ascii_lowercase().chars().collect::<Vec<_>>(),
        &host.chars().collect::<Vec<_>>(),
    )
}

fn glob_host_pattern(pattern: &[char], host: &[char]) -> bool {
    let (mut p, mut h) = (0, 0);
    let mut star = None;
    let mut swallowed = 0;
    while h < host.len() {
        if pattern.get(p) == Some(&'*') {
            star = Some(p);
            p += 1;
            swallowed = h;
        } else if pattern.get(p) == Some(&'?') || pattern.get(p).is_some_and(|c| *c == host[h]) {
            p += 1;
            h += 1;
        } else if let Some(position) = star {
            p = position + 1;
            swallowed += 1;
            h = swallowed;
        } else {
            return false;
        }
    }
    while pattern.get(p) == Some(&'*') {
        p += 1;
    }
    p == pattern.len()
}

/// Returns the pattern list to leave on a shared line, or `None` when the
/// whole line belongs only to this host and should be removed. A wildcard
/// line is narrowed with a negation for the accepted host so other servers
/// covered by the same wildcard keep their protection.
fn replacement_patterns_for_host(patterns: &str, host: &str) -> Option<String> {
    let parts: Vec<&str> = patterns.split(',').filter(|p| !p.is_empty()).collect();
    let mut kept: Vec<String> = parts
        .iter()
        .filter(|pattern| {
            let positive = pattern.strip_prefix('!').unwrap_or(pattern);
            // Only a literal spelling of this host can be removed safely.
            // A wildcard or hashed pattern may cover other hosts too; keep
            // it and narrow it below with a negation for the accepted host.
            positive != host
        })
        .map(|pattern| (*pattern).to_string())
        .collect();
    if kept.is_empty() {
        return None;
    }
    // A remaining wildcard/pattern still covers this host. Narrow it with a
    // negation; unrelated names on the same line can simply stay as they are.
    let still_covers_host = kept
        .iter()
        .any(|pattern| !pattern.starts_with('!') && host_pattern_matches(pattern, host));
    if still_covers_host {
        kept.push(format!("!{host}"));
    }
    Some(kept.join(","))
}

/// Record `key` as the only explicit key for `host:port`, removing or narrowing
/// every plain entry that applied to it. Accepting a changed key means the
/// user decided this address now belongs to a different server.
fn replace_host_key(host: &str, port: u16, key: &PublicKey, known_hosts: &Path) -> Result<()> {
    let _guard = KNOWN_HOSTS_LOCK.lock();
    let entries = read_known_host_entries(host, port, known_hosts).map_err(|error| {
        AppError::new(format!("cannot read {}: {error}", known_hosts.display()))
    })?;
    let stale: Vec<(usize, Option<String>)> = entries
        .iter()
        .filter(|entry| entry.marker == HostMarker::Plain)
        .map(|entry| {
            (
                entry.line,
                replacement_patterns_for_host(&entry.patterns, &known_host_name(host, port)),
            )
        })
        .collect();
    if stale.is_empty() {
        return learn_known_hosts_path(host, port, key, known_hosts)
            .map_err(|e| AppError::new(format!("cannot update {}: {e}", known_hosts.display())));
    }
    let content = std::fs::read_to_string(known_hosts)?;
    let mut kept = String::with_capacity(content.len() + 128);
    for (index, line) in content.split_inclusive('\n').enumerate() {
        let line_number = index + 1;
        match stale.iter().find(|(number, _)| *number == line_number) {
            Some((_, Some(patterns))) => kept.push_str(
                &line.replacen(
                    &entries
                        .iter()
                        .find(|entry| entry.line == line_number)
                        .expect("stale line has an entry")
                        .patterns,
                    patterns,
                    1,
                ),
            ),
            Some((_, None)) => {}
            None => kept.push_str(line),
        }
    }
    // The new key goes in the same atomic replacement as the entries it
    // replaces: a partial write could leave the host with no pin at all.
    let entry = known_host_name(host, port);
    let key = key
        .to_openssh()
        .map_err(|e| AppError::new(format!("invalid host key: {e}")))?;
    if !kept.is_empty() && !kept.ends_with('\n') {
        kept.push('\n');
    }
    kept.push_str(&format!("{entry} {key}\n"));
    crate::store::write_owner_only(known_hosts, &kept)
        .map_err(|e| AppError::new(format!("cannot update {}: {e}", known_hosts.display())))
}

/// Accept the key a host presented after it was refused as changed:
/// `public_key` is the OpenSSH public key line from the reported
/// `HostKeyChange`, and it replaces the host's `known_hosts` entries.
pub fn accept_host_key(host: &str, port: u16, public_key: &str) -> Result<()> {
    let key = PublicKey::from_openssh(public_key)
        .map_err(|e| AppError::new(format!("invalid host key: {e}")))?;
    let known_hosts = known_hosts_file()
        .ok_or_else(|| AppError::new("cannot locate ~/.ssh/known_hosts: no home directory"))?;
    replace_host_key(host, port, &key, &known_hosts)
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
        // Filled in by the command layer that reports this to the user
        // (`session::host_keys`), which is what binds a later acceptance to
        // the key seen here.
        id: String::new(),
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

/// One authenticated SSH transport, and everything that has to outlive the
/// sessions running on it. A shell is one channel of it, the Filer's SFTP
/// subsystem another, and a duplicated tab is simply one more — which is why
/// this is shared: a server behind MFA asks for the second factor when the
/// transport is built, so every session that rides on this one gets in
/// without asking again.
///
/// The transport goes down when the last session holding it lets go (see
/// `Drop`), not when the session that opened it ends: a duplicate outlives
/// the tab it was duplicated from.
pub struct SharedTransport {
    handle: Arc<Handle<Client>>,
    /// Taken by `Drop`, which needs to own the hops to tear them down.
    hops: Option<Hops>,
    /// Who this transport logged in as, and where; see `Endpoint`.
    endpoint: Endpoint,
}

/// The login a transport is: a session may only be opened on one that went
/// to the same place as the profile asking. The frontend passes a tab's own
/// profile, so this never fires in practice — but a shell on a host other
/// than the one the tab names is the kind of mix-up that is worth an error
/// rather than trust, so the two are compared before a channel is opened.
///
/// The jump host is part of it: the same address behind a different jump
/// host is a different machine on a different network.
#[derive(Clone, PartialEq, Eq)]
struct Endpoint {
    username: String,
    host: String,
    port: u16,
    jump_profile_id: Option<String>,
}

impl Endpoint {
    fn of(profile: &SessionProfile) -> Self {
        Self {
            username: profile.username.clone().unwrap_or_default(),
            host: profile.host.clone().unwrap_or_default(),
            port: profile.port.unwrap_or(22),
            jump_profile_id: profile.jump_profile_id.clone().filter(|id| !id.is_empty()),
        }
    }
}

impl SharedTransport {
    /// Whether a session for `profile` may run on this transport: it has to
    /// be the same login, and the transport has to still be up.
    fn carries(&self, profile: &SessionProfile) -> Result<()> {
        if self.endpoint != Endpoint::of(profile) {
            return Err(AppError::new(
                "that session is connected to a different server",
            ));
        }
        if self.is_closed() {
            return Err(AppError::new(
                "the connection this session would share has gone down",
            ));
        }
        Ok(())
    }

    /// Whether the transport has gone down, so a session that asked to run
    /// on it is told rather than left with a channel that will never open.
    fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }
}

impl Drop for SharedTransport {
    /// Ends the transport once nothing runs on it any more. Disconnecting is
    /// asynchronous and dropping is not, so the goodbye is sent from a task;
    /// the handle and the hops are moved into it and released there.
    fn drop(&mut self) {
        let handle = self.handle.clone();
        let hops = self.hops.take();
        spawn_detached(async move {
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
    transport: Arc<SharedTransport>,
    channel: Channel<Msg>,
    /// Channel output received while waiting for PTY/shell replies.
    pending: std::collections::VecDeque<ChannelMsg>,
}

impl SshConnection {
    /// The transport this session runs on, for [`SshTransports`] to hand to
    /// the next session opened on it.
    pub fn transport(&self) -> Arc<SharedTransport> {
        self.transport.clone()
    }
}

/// The transports open sessions are running on, keyed by session id, so
/// `open_session` can put a new session on one instead of authenticating
/// again (`reuse_session_id`).
///
/// The entries are weak: a transport stays up only while a session holds it,
/// and an id whose transport has gone is simply one that has to be dialled
/// again. Dead entries are swept whenever one is added.
#[derive(Default)]
pub struct SshTransports {
    open: Mutex<std::collections::HashMap<String, std::sync::Weak<SharedTransport>>>,
    connecting: Mutex<std::collections::HashMap<String, (u64, CancellationToken)>>,
    cancelled_before_start: Mutex<std::collections::HashSet<String>>,
    next_generation: std::sync::atomic::AtomicU64,
}

/// Cancels this attempt on `close_session` and unregisters it on drop.
pub struct ActiveConnect<'a> {
    transports: &'a SshTransports,
    session_id: String,
    generation: u64,
    cancel: CancellationToken,
}

impl ActiveConnect<'_> {
    pub fn cancellation(&self) -> CancellationToken {
        self.cancel.clone()
    }
}

impl Drop for ActiveConnect<'_> {
    fn drop(&mut self) {
        self.transports
            .finish_connect(&self.session_id, self.generation);
    }
}

impl SshTransports {
    /// Records the transport `session_id` runs on. The same transport is
    /// registered once per session using it, so duplicating a duplicate
    /// works and closing the first tab changes nothing for the others.
    pub fn register(&self, session_id: &str, transport: &Arc<SharedTransport>) {
        let mut open = self.open.lock();
        open.retain(|_, weak| weak.strong_count() > 0);
        open.insert(session_id.to_string(), Arc::downgrade(transport));
    }

    pub fn forget(&self, session_id: &str) {
        self.open.lock().remove(session_id);
    }

    /// Registers a connection attempt before network I/O. A close while it
    /// is in progress finds and cancels it; replacing an older attempt with
    /// the same id cancels that one too.
    pub fn begin_connect(&self, session_id: &str) -> ActiveConnect<'_> {
        let generation = self
            .next_generation
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let cancel = CancellationToken::new();
        if self.cancelled_before_start.lock().remove(session_id) {
            cancel.cancel();
        }
        let previous = self
            .connecting
            .lock()
            .insert(session_id.to_string(), (generation, cancel.clone()));
        if let Some((_, previous)) = previous {
            previous.cancel();
        }
        ActiveConnect {
            transports: self,
            session_id: session_id.to_string(),
            generation,
            cancel,
        }
    }

    fn finish_connect(&self, session_id: &str, generation: u64) {
        let mut connecting = self.connecting.lock();
        if connecting
            .get(session_id)
            .is_some_and(|(current, _)| *current == generation)
        {
            connecting.remove(session_id);
        }
    }

    /// Cancels the current attempt without removing its registration; the
    /// connecting task's RAII guard performs the final cleanup.
    pub fn cancel_connect(&self, session_id: &str, remember_if_absent: bool) {
        if let Some((_, cancel)) = self.connecting.lock().get(session_id) {
            cancel.cancel();
        } else if remember_if_absent {
            // The close overtook open_session's registration. Remember it for
            // the first attempt with this id only; a later explicit reconnect
            // must not inherit the cancellation.
            self.cancelled_before_start
                .lock()
                .insert(session_id.to_string());
        }
    }

    /// The transport `session_id` is running on, while it is still up.
    pub fn get(&self, session_id: &str) -> Option<Arc<SharedTransport>> {
        let transport = self.open.lock().get(session_id)?.upgrade()?;
        (!transport.is_closed()).then_some(transport)
    }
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

pub enum ConnectOutcome {
    Ready(SshConnection),
    /// The handshake was refused because the host's key changed; nothing was
    /// opened. The user may accept the key and connect again.
    HostKeyChanged(HostKeyChange),
}

/// An SSH transport that carries only the SFTP subsystem: a file-transfer
/// session with no shell channel or PTY. See `spawn_sftp`.
pub struct SftpConnection {
    transport: Arc<SharedTransport>,
}

impl SftpConnection {
    /// The transport this session runs on; see [`SshConnection::transport`].
    pub fn transport(&self) -> Arc<SharedTransport> {
        self.transport.clone()
    }
}

pub enum SftpConnectOutcome {
    Ready(SftpConnection),
    HostKeyChanged(HostKeyChange),
}

/// An authenticated transport together with the jump-host transports it
/// runs over.
struct Transport {
    handle: Handle<Client>,
    hops: Hops,
}

/// An authenticated transport, or the host-key decision that has to be made
/// before one can be established. Shared by the shell and SFTP entry points.
enum HandleOutcome {
    Ready(Transport),
    HostKeyChanged(HostKeyChange),
}

/// One hop of a connection: its transport, or the host-key decision that
/// stopped the chain there.
enum HopOutcome {
    Ready(Handle<Client>),
    HostKeyChanged(HostKeyChange),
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
    cancel: &CancellationToken,
) -> Result<HandleOutcome> {
    let mut hops: Vec<Handle<Client>> = Vec::with_capacity(jumps.len());
    for (index, jump) in jumps.iter().enumerate() {
        let via = index.checked_sub(1).map(|previous| Via {
            handle: &hops[previous],
            label: jumps[previous].address(),
        });
        match connect_hop(jump, via.as_ref(), prompter, cancel).await? {
            HopOutcome::Ready(handle) => hops.push(handle),
            HopOutcome::HostKeyChanged(change) => {
                return Ok(HandleOutcome::HostKeyChanged(change));
            }
        }
    }
    // One hop per jump host, so the two lists end together.
    let via = jumps.last().zip(hops.last()).map(|(jump, handle)| Via {
        handle,
        label: jump.address(),
    });
    match connect_hop(profile, via.as_ref(), prompter, cancel).await? {
        HopOutcome::Ready(handle) => Ok(HandleOutcome::Ready(Transport {
            handle,
            hops: Hops(hops),
        })),
        HopOutcome::HostKeyChanged(change) => Ok(HandleOutcome::HostKeyChanged(change)),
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
/// Waits for a bounded network operation unless the user closes the attempt.
async fn run_cancellable<F, T>(
    cancel: &CancellationToken,
    operation: F,
) -> std::result::Result<T, AppError>
where
    F: std::future::Future<Output = std::result::Result<T, tokio::time::error::Elapsed>>,
{
    tokio::select! {
        _ = cancel.cancelled() => Err(AppError::cancelled("connection attempt cancelled")),
        result = operation => result.map_err(|_| AppError::new("the SSH server stopped responding")),
    }
}

async fn connect_hop(
    profile: &SessionProfile,
    via: Option<&Via<'_>>,
    prompter: &AuthPrompter<'_>,
    cancel: &CancellationToken,
) -> Result<HopOutcome> {
    let host = profile
        .host
        .clone()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| AppError::new("session is missing a host"))?;
    let port = profile.port.unwrap_or(22);
    let username = profile
        .username
        .clone()
        .filter(|u| !u.is_empty())
        .ok_or_else(|| AppError::new("session is missing a username"))?;

    let config = Arc::new(client_config(profile));
    let handler = Client {
        host: host.clone(),
        port,
        known_hosts: None,
    };

    let timeout_error = || {
        AppError::new(match via {
            None => format!(
                "{host}:{port} did not complete the SSH handshake within {}s; \
                 the device stopped responding mid-negotiation",
                HANDSHAKE_TIMEOUT.as_secs()
            ),
            Some(via) => format!(
                "{host}:{port} did not complete the SSH handshake within {}s \
                 via {}; the device stopped responding mid-negotiation",
                HANDSHAKE_TIMEOUT.as_secs(),
                via.label
            ),
        })
    };
    let handshake = async {
        match via {
            None => tokio::time::timeout(
                HANDSHAKE_TIMEOUT,
                client::connect(config, (host.as_str(), port), handler),
            )
            .await
            .map_err(|_| timeout_error()),
            Some(via) => {
                // What OpenSSH's `-W host:port` asks the jump host for: a plain
                // TCP connection from it to the target, which then carries the
                // target's own SSH handshake.
                let opened = tokio::time::timeout(
                    CHANNEL_OPEN_TIMEOUT,
                    via.handle.channel_open_direct_tcpip(
                        host.as_str(),
                        u32::from(port),
                        "127.0.0.1",
                        0,
                    ),
                )
                .await;
                let tunnel = match opened {
                    Ok(Ok(tunnel)) => tunnel,
                    Ok(Err(error)) => {
                        return Err(AppError::new(format!(
                            "jump host {} cannot reach {host}:{port}: {error}",
                            via.label
                        )));
                    }
                    Err(_) => {
                        return Err(AppError::new(format!(
                            "jump host {} did not answer the tunnel request in time",
                            via.label
                        )));
                    }
                };
                tokio::time::timeout(
                    HANDSHAKE_TIMEOUT,
                    client::connect_stream(config, tunnel.into_stream(), handler),
                )
                .await
                .map_err(|_| timeout_error())
            }
        }
    };
    let connected = tokio::select! {
        _ = cancel.cancelled() => return Err(AppError::cancelled("connection attempt cancelled")),
        result = handshake => result?,
    };

    let mut handle = match connected {
        Ok(handle) => handle,
        Err(HandshakeError::HostKeyChanged {
            known_hosts,
            line,
            key,
        }) => {
            return Ok(HopOutcome::HostKeyChanged(describe_host_key_change(
                &host,
                port,
                &known_hosts,
                line,
                &key,
            )?));
        }
        Err(HandshakeError::Unverifiable(detail) | HandshakeError::Unrecorded(detail)) => {
            return Err(AppError::new(match via {
                None => format!("cannot check the host key of {host}:{port}: {detail}"),
                Some(via) => format!(
                    "cannot check the host key of {host}:{port} via {}: {detail}",
                    via.label
                ),
            }));
        }
        Err(HandshakeError::Ssh(e)) => {
            let reason = handshake_failure(&e, profile.legacy_compat);
            return Err(AppError::new(match via {
                None => format!("cannot reach {host}:{port}: {reason}"),
                Some(via) => format!("cannot reach {host}:{port} via {}: {reason}", via.label),
            }));
        }
    };

    let address = format!("{host}:{port}");
    let authentication = authenticate_inner(
        &mut handle,
        profile,
        &username,
        &address,
        prompter,
        Some(cancel),
    );
    tokio::select! {
        _ = cancel.cancelled() => return Err(AppError::cancelled("authentication cancelled")),
        result = authentication => result?,
    }
    Ok(HopOutcome::Ready(handle))
}

pub async fn connect(
    profile: &SessionProfile,
    jumps: &[SessionProfile],
    prompter: &AuthPrompter<'_>,
    cancel: &CancellationToken,
    cols: u16,
    rows: u16,
) -> Result<ConnectOutcome> {
    let Transport { handle, hops } = match connect_handle(profile, jumps, prompter, cancel).await? {
        HandleOutcome::Ready(transport) => transport,
        HandleOutcome::HostKeyChanged(change) => {
            return Ok(ConnectOutcome::HostKeyChanged(change));
        }
    };
    let transport = Arc::new(SharedTransport {
        handle: Arc::new(handle),
        hops: Some(hops),
        endpoint: Endpoint::of(profile),
    });

    Ok(ConnectOutcome::Ready(
        open_shell(transport, profile, cols, rows, cancel).await?,
    ))
}

/// Opens another shell on a transport that is already authenticated: one
/// more channel of the same SSH connection, which is what a duplicated tab
/// runs on. Nothing is negotiated and nothing is asked — the point of it for
/// anyone behind MFA, who would otherwise answer a challenge per tab.
pub async fn connect_on(
    transport: Arc<SharedTransport>,
    profile: &SessionProfile,
    cancel: &CancellationToken,
    cols: u16,
    rows: u16,
) -> Result<SshConnection> {
    // A transport that cannot carry this profile is refused under its own
    // name (`carries`); only a channel the server will not grant is framed
    // as the session limit it usually is.
    transport.carries(profile)?;
    open_shell(transport, profile, cols, rows, cancel)
        .await
        .map_err(|e| {
            AppError::new(format!(
                "the server refused another channel on this connection \
             (sshd limits them with MaxSessions, 10 by default): {e}"
            ))
        })
}

/// The terminal type a shell asks its PTY for.
///
/// Old switches cannot handle a 256-colour terminal type: their SSH server
/// fails the login outright when the PTY asks for `xterm-256color` (a
/// documented FSOS defect, and the reason mature clients ask for plain
/// `xterm`). The legacy opt-in marks exactly those devices, so they get the
/// name their firmware knows; everything else keeps the 256-colour name so
/// modern CLI applications can select their 24-bit colour output.
fn pty_terminal_type(profile: &SessionProfile) -> &'static str {
    if profile.legacy_compat {
        "xterm"
    } else {
        "xterm-256color"
    }
}

/// Requests one interactive shell — a channel with a PTY on it — of an
/// authenticated transport.
async fn open_shell(
    transport: Arc<SharedTransport>,
    profile: &SessionProfile,
    cols: u16,
    rows: u16,
    cancel: &CancellationToken,
) -> Result<SshConnection> {
    let opened = tokio::time::timeout(
        CHANNEL_OPEN_TIMEOUT,
        transport.handle.channel_open_session(),
    );
    let mut channel = run_cancellable(cancel, opened).await.map_err(|e| {
        AppError::new(format!("the server did not accept a session channel: {e}"))
    })??;
    let mut pending = std::collections::VecDeque::new();
    channel
        .request_pty(
            true,
            pty_terminal_type(profile),
            cols.max(1) as u32,
            rows.max(1) as u32,
            0,
            0,
            &[],
        )
        .await
        .map_err(AppError::from)?;
    wait_channel_success(
        &mut channel,
        &mut pending,
        "PTY",
        CHANNEL_OPEN_TIMEOUT,
        cancel,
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
    channel.request_shell(true).await.map_err(AppError::from)?;
    wait_channel_success(
        &mut channel,
        &mut pending,
        "shell",
        CHANNEL_OPEN_TIMEOUT,
        cancel,
    )
    .await?;

    Ok(SshConnection {
        transport,
        channel,
        pending,
    })
}

/// Waits for a channel request's explicit success/failure reply. Data and
/// EOF arriving first are appended to `pending` and replayed by the session
/// loop, because `Channel::wait` consumes them from the receive queue.
async fn wait_channel_success(
    channel: &mut Channel<Msg>,
    pending: &mut std::collections::VecDeque<ChannelMsg>,
    request: &str,
    timeout: Duration,
    cancel: &CancellationToken,
) -> Result<()> {
    let wait = async {
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => return Ok(()),
                Some(ChannelMsg::Failure) => {
                    return Err(AppError::new(format!(
                        "the SSH server refused the {request} request"
                    )));
                }
                Some(ChannelMsg::Close | ChannelMsg::Eof) | None => {
                    return Err(AppError::new(format!(
                        "the SSH channel closed before answering the {request} request"
                    )));
                }
                Some(message) => pending.push_back(message),
            }
        }
    };
    tokio::select! {
        _ = cancel.cancelled() => Err(AppError::cancelled("session opening cancelled")),
        result = tokio::time::timeout(timeout, wait) => result
            .map_err(|_| AppError::new(format!("the server did not answer the {request} request in time")))?,
    }
}

/// Opens an SFTP-only session: the same SSH handshake and authentication as a
/// shell session, but no channel is requested up front. The SFTP subsystem is
/// opened lazily on the first file request, exactly as it is for a shell
/// session's Filer.
pub async fn connect_sftp(
    profile: &SessionProfile,
    jumps: &[SessionProfile],
    prompter: &AuthPrompter<'_>,
    cancel: &CancellationToken,
) -> Result<SftpConnectOutcome> {
    match connect_handle(profile, jumps, prompter, cancel).await? {
        HandleOutcome::Ready(Transport { handle, hops }) => {
            Ok(SftpConnectOutcome::Ready(SftpConnection {
                transport: Arc::new(SharedTransport {
                    handle: Arc::new(handle),
                    hops: Some(hops),
                    endpoint: Endpoint::of(profile),
                }),
            }))
        }
        HandleOutcome::HostKeyChanged(change) => Ok(SftpConnectOutcome::HostKeyChanged(change)),
    }
}

/// A file session on a transport that is already authenticated; the SFTP
/// counterpart of [`connect_on`]. Duplicate Tab hands this the transport of
/// a connected file session, which shares the connection rather than
/// logging in to it again. A transport that cannot carry the profile is an
/// error rather than a fallback to a login of its own.
pub fn connect_sftp_on(
    transport: Arc<SharedTransport>,
    profile: &SessionProfile,
) -> Result<SftpConnection> {
    transport.carries(profile)?;
    Ok(SftpConnection { transport })
}

/// Authenticates one hop. The profile's own method goes first; a server that
/// answers it with "not enough, continue with keyboard-interactive" — the
/// shape every SSH MFA deployment takes, whether the second factor is a TOTP
/// code, a push, or a menu — is then followed through `keyboard_interactive`,
/// which asks the user for each round.
///
/// `address` is the `host:port` being authenticated against, which is a jump
/// host for every hop but the last, so the user can see who is asking.
#[cfg(test)]
async fn authenticate<H: client::Handler>(
    handle: &mut Handle<H>,
    profile: &SessionProfile,
    username: &str,
    address: &str,
    prompter: &AuthPrompter<'_>,
) -> Result<()> {
    authenticate_inner(handle, profile, username, address, prompter, None).await
}

async fn ssh_reply<T, E, F>(cancel: Option<&CancellationToken>, operation: F) -> Result<T>
where
    E: std::fmt::Display,
    F: std::future::Future<Output = std::result::Result<T, E>>,
{
    let operation = async {
        tokio::time::timeout(AUTH_REPLY_TIMEOUT, operation)
            .await
            .map_err(|_| AppError::new("the SSH server did not answer authentication in time"))?
            .map_err(AppError::new)
    };
    match cancel {
        Some(cancel) => tokio::select! {
            _ = cancel.cancelled() => Err(AppError::cancelled("authentication cancelled")),
            result = operation => result,
        },
        None => operation.await,
    }
}

async fn authenticate_inner<H: client::Handler>(
    handle: &mut Handle<H>,
    profile: &SessionProfile,
    username: &str,
    address: &str,
    prompter: &AuthPrompter<'_>,
    cancel: Option<&CancellationToken>,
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
    } = ssh_reply(cancel, handle.authenticate_none(username)).await?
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
            let outcome = password_method(
                handle, username, address, prompter, &offered, password, cancel,
            )
            .await?;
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
            let path = expand_tilde(&path);
            let passphrase = profile.passphrase.as_deref().filter(|p| !p.is_empty());
            let key = russh::keys::load_secret_key(&path, passphrase)
                .map_err(|e| AppError::new(format!("cannot load {path}: {e}")))?;
            // Modern servers reject SHA-1 RSA signatures; ask the server which
            // hash it accepts before signing.
            let hash = handle.best_supported_rsa_hash().await?.flatten();
            ssh_reply(
                cancel,
                handle.authenticate_publickey(
                    username,
                    PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                ),
            )
            .await?
        }
        AuthKind::Agent => authenticate_agent(handle, username, cancel).await?,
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
        return keyboard_interactive(handle, username, address, prompter, saved, note, cancel)
            .await;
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
    cancel: Option<&CancellationToken>,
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
        let result = ssh_reply(
            cancel,
            handle.authenticate_password(username, password.clone()),
        )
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
        let Some(answers) = prompter.ask(challenge, cancel).await? else {
            return Err(AppError::cancelled(format!(
                "authentication for {username} was cancelled"
            )));
        };
        let password = answers.into_iter().next().unwrap_or_default();
        let result = ssh_reply(
            cancel,
            handle.authenticate_password(username, password.clone()),
        )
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
    cancel: Option<&CancellationToken>,
) -> Result<()> {
    let mut reply = ssh_reply(
        cancel,
        handle.authenticate_keyboard_interactive_start(username, None),
    )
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
            match prompter.ask(challenge, cancel).await? {
                Some(answers) => answers,
                None => {
                    return Err(AppError::cancelled(format!(
                        "authentication for {username} was cancelled"
                    )));
                }
            }
        };
        reply = ssh_reply(
            cancel,
            handle.authenticate_keyboard_interactive_respond(answers),
        )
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
    cancel: Option<&CancellationToken>,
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
        let operation = async {
            match &identity {
                russh::keys::agent::AgentIdentity::PublicKey { key, .. } => {
                    handle
                        .authenticate_publickey_with(username, key.clone(), hash, &mut agent)
                        .await
                }
                russh::keys::agent::AgentIdentity::Certificate { certificate, .. } => {
                    handle
                        .authenticate_certificate_with(
                            username,
                            certificate.clone(),
                            hash,
                            &mut agent,
                        )
                        .await
                }
            }
        };
        let result = ssh_reply(cancel, operation)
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
    events: Arc<dyn EventSink>,
    id: String,
    conn: SshConnection,
    mut rx: Receiver<SessionCommand>,
    recorder: Option<Recorder>,
) {
    spawn_detached(async move {
        let SshConnection {
            transport,
            channel,
            mut pending,
        } = conn;
        // Held for as long as this session runs; the transport goes down
        // when the last session on it drops its share (see SharedTransport).
        let handle = transport.handle.clone();
        let (mut reader, writer) = channel.split();
        let mut pump = OutputPump::new(events.clone(), id.clone(), recorder);
        let mut exit_status: Option<u32> = None;
        while let Some(message) = pending.pop_front() {
            match message {
                ChannelMsg::Data { data } => pump.push(&data),
                ChannelMsg::ExtendedData { data, .. } => pump.push(&data),
                ChannelMsg::ExitStatus { exit_status: code } => exit_status = Some(code),
                ChannelMsg::Eof | ChannelMsg::Close => {}
                _ => {}
            }
        }
        pump.flush();
        // Shared with the tasks that serve Filer requests: opening the sftp
        // subsystem can take seconds, or never answer at all on old firmware,
        // and must not hold up the shell channel.
        let sftp: Arc<tokio::sync::Mutex<Option<Arc<SftpSession>>>> =
            Arc::new(tokio::sync::Mutex::new(None));
        // File and cwd requests run independently of the terminal loop. They
        // keep the transport alive and are aborted only for a requested close.
        let mut background = tokio::task::JoinSet::new();
        // Set when the frontend asked for the close; see `emit_state`.
        let mut close_requested = false;
        // Output is buffered until this deadline so a burst of channel messages
        // reaches the UI as one event; see `OUTPUT_FLUSH_DELAY`.
        let mut flush_deadline: Option<tokio::time::Instant> = None;

        emit_state(events.as_ref(), &id, "connected", None);

        loop {
            let flush_wait = flush_deadline;
            tokio::select! {
                _ = async move {
                    match flush_wait {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending::<()>().await,
                    }
                }, if flush_deadline.is_some() => {
                    flush_deadline = None;
                    pump.flush();
                }
                msg = reader.wait() => {
                    match msg {
                        Some(ChannelMsg::Data { data }) => {
                            pump.push(&data);
                            if flush_deadline.is_none() {
                                flush_deadline =
                                    Some(tokio::time::Instant::now() + super::OUTPUT_FLUSH_DELAY);
                            }
                        }
                        Some(ChannelMsg::ExtendedData { data, .. }) => {
                            pump.push(&data);
                            if flush_deadline.is_none() {
                                flush_deadline =
                                    Some(tokio::time::Instant::now() + super::OUTPUT_FLUSH_DELAY);
                            }
                        }
                        Some(ChannelMsg::ExitStatus { exit_status: code }) => exit_status = Some(code),
                        Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                        Some(_) => {}
                    }
                }
                cmd = rx.recv() => {
                    match cmd {
                        Some(SessionCommand::Write(data)) => {
                            let write = tokio::time::timeout(
                                CHANNEL_WRITE_TIMEOUT,
                                writer.data_bytes(data),
                            ).await;
                            if !matches!(write, Ok(Ok(()))) {
                                break;
                            }
                        }
                        Some(SessionCommand::WriteConfirmed { data, reply }) => {
                            let result = match tokio::time::timeout(
                                CHANNEL_WRITE_TIMEOUT,
                                writer.data_bytes(data),
                            ).await {
                                Ok(result) => result.map_err(AppError::from),
                                Err(_) => Err(AppError::new("timed out writing to the SSH channel")),
                            };
                            let failed = result.is_err();
                            let _ = reply.send(result);
                            if failed {
                                break;
                            }
                        }
                        Some(SessionCommand::Resize { cols, rows }) => {
                            if let Err(error) =
                                writer.window_change(cols as u32, rows as u32, 0, 0).await
                            {
                                crate::log_error!(
                                    "EdgeTerm: could not resize the SSH terminal: {error}"
                                );
                            }
                        }
                        Some(SessionCommand::Sftp { request, reply }) => {
                            // The setup runs off the session loop as well: an old
                            // server that accepts the channel but never answers
                            // the subsystem request would otherwise freeze the
                            // terminal until the session ends. The task owns a
                            // transport share so closing the last shell cannot
                            // tear down a transfer that is still running.
                            let handle = handle.clone();
                            let transport = transport.clone();
                            let sftp = sftp.clone();
                            background.spawn(async move {
                                let _transport = transport.clone();
                                let result = match ensure_sftp_shared(&handle, &sftp).await {
                                    Ok(session) => {
                                        run_sftp(session, request, Some(transport)).await
                                    }
                                    Err(e) => Err(e),
                                };
                                let _ = reply.send(result);
                            });
                        }
                        Some(SessionCommand::QueryCwd { reply }) => {
                            // Its own exec channel, off the session loop, so
                            // the shell channel is neither written to nor
                            // held up.
                            let handle = handle.clone();
                            let transport = transport.clone();
                            background.spawn(async move {
                                let _transport = transport;
                                let _ = reply.send(remote_cwd(handle).await);
                            });
                        }
                        Some(SessionCommand::Close) | None => {
                            close_requested = true;
                            // A writer blocked on the remote channel window
                            // must not make Close wait behind it. Keep the
                            // terminal teardown bounded; the transport owns
                            // the underlying socket and is dropped below.
                            let _ = tokio::time::timeout(CHANNEL_CLOSE_TIMEOUT, async {
                                let _ = writer.eof().await;
                                let _ = writer.close().await;
                            })
                            .await;
                            break;
                        }
                    }
                }
            }
        }

        pump.flush();
        if !close_requested {
            emit_state(
                events.as_ref(),
                &id,
                "closed",
                exit_status.map(|c| format!("exit status {c}")),
            );
        }
        if close_requested {
            background.abort_all();
        } else {
            // Detach deliberately: dropping a JoinSet aborts its tasks, while
            // a peer-initiated shell close must not cancel an active copy.
            background.detach_all();
        }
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
    events: Arc<dyn EventSink>,
    id: String,
    conn: SftpConnection,
    mut rx: Receiver<SessionCommand>,
) {
    spawn_detached(async move {
        let SftpConnection { transport } = conn;
        let handle = transport.handle.clone();
        let mut sftp: Option<Arc<SftpSession>> = None;
        let mut background = tokio::task::JoinSet::new();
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
                                    let transport = transport.clone();
                                    background.spawn(async move {
                                        let _transport = transport.clone();
                                        let _ = reply.send(
                                            run_sftp(session, request, Some(transport)).await,
                                        );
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
            emit_state(events.as_ref(), &id, "closed", None);
        }
        if close_requested {
            background.abort_all();
        } else {
            background.detach_all();
        }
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

/// Maximum stdout accepted from a one-shot exec script. Monitor samples are a
/// few kilobytes; the cap keeps a misbehaving command from growing memory.
const EXEC_OUTPUT_LIMIT: usize = 512 * 1024;

/// Runs a POSIX `sh` script on the server over a fresh exec channel of the
/// transport and returns its stdout. Used by the resource monitor for the
/// active SSH session without touching the interactive shell channel.
pub async fn exec_capture(
    transport: &Arc<SharedTransport>,
    script: &str,
    timeout: Duration,
) -> Result<String> {
    let handle = transport.handle.clone();
    let run = async {
        let mut channel = handle.channel_open_session().await?;
        channel.exec(true, "sh").await?;
        channel.data_bytes(script.as_bytes().to_vec()).await?;
        channel.eof().await?;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut status = None;
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => {
                    if stdout.len() + data.len() > EXEC_OUTPUT_LIMIT {
                        let _ = channel.close().await;
                        return Err(AppError::new("the remote command produced too much output"));
                    }
                    stdout.extend_from_slice(&data);
                }
                ChannelMsg::ExtendedData { data, .. } => stderr.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        if status.is_some_and(|code| code != 0) {
            let detail = String::from_utf8_lossy(&stderr);
            let detail = detail.trim();
            return Err(AppError::new(if detail.is_empty() {
                format!(
                    "the remote command exited with status {}",
                    status.unwrap_or(1)
                )
            } else {
                format!("the remote command failed: {detail}")
            }));
        }
        Ok(String::from_utf8_lossy(&stdout).into_owned())
    };
    tokio::time::timeout(timeout, run).await.map_err(|_| {
        AppError::new(format!(
            "the remote command did not answer within {}s",
            timeout.as_secs()
        ))
    })?
}

async fn ensure_sftp(
    handle: &Handle<Client>,
    slot: &mut Option<Arc<SftpSession>>,
) -> Result<Arc<SftpSession>> {
    if let Some(existing) = slot {
        return Ok(existing.clone());
    }
    // Old firmware can accept the session and then never answer the open;
    // without a deadline the Filer would spin forever.
    let mut channel = tokio::time::timeout(SFTP_SUBSYSTEM_TIMEOUT, handle.channel_open_session())
        .await
        .map_err(|_| AppError::new("the server did not accept an sftp channel"))??;
    channel.request_subsystem(true, "sftp").await?;
    // `request_subsystem` only sends the request. Wait for the server's
    // answer before speaking SFTP: a server without the subsystem refuses at
    // once, while the SFTP handshake would wait out russh-sftp's request
    // timeout for a version that never comes.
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

/// [`ensure_sftp`] behind the shell session's shared slot. The lock serialises
/// the setup so two Filer requests arriving together open one subsystem.
async fn ensure_sftp_shared(
    handle: &Handle<Client>,
    slot: &tokio::sync::Mutex<Option<Arc<SftpSession>>>,
) -> Result<Arc<SftpSession>> {
    let mut guard = slot.lock().await;
    ensure_sftp(handle, &mut guard).await
}

async fn run_sftp(
    sftp: Arc<SftpSession>,
    request: SftpRequest,
    transport: Option<Arc<SharedTransport>>,
) -> Result<SftpResponse> {
    match request {
        SftpRequest::Home => Ok(SftpResponse::Path(sftp.canonicalize(".").await?)),
        SftpRequest::Canonicalize { path } => {
            Ok(SftpResponse::Path(sftp.canonicalize(path).await?))
        }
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
                    is_symlink: meta.is_symlink(),
                    size: meta.size.unwrap_or(0),
                    modified: meta.mtime.map(|t| t as i64),
                    permissions: meta.permissions,
                    owner: meta.user.clone(),
                    group: meta.group.clone(),
                });
            }
            sort_entries(&mut entries);
            Ok(SftpResponse::Listing(DirListing {
                path: base,
                entries,
            }))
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
        SftpRequest::Remove {
            path,
            is_dir,
            recursive,
            progress,
            cancel,
        } => {
            if recursive && is_remote_filesystem_root(&path) {
                return Err(AppError::new("refusing to delete the remote root"));
            }
            if is_dir {
                if recursive {
                    remove_remote_tree(&sftp, &path, progress.as_ref(), &cancel).await?;
                } else {
                    cancel.check()?;
                    sftp.remove_dir(path).await?;
                    ProgressReporter::begin(progress.as_ref(), 0).finish(1);
                }
            } else {
                cancel.check()?;
                sftp.remove_file(path).await?;
                ProgressReporter::begin(progress.as_ref(), 0).finish(1);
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
            download_file(&sftp, &remote, &local, progress.as_ref(), &cancel).await?;
            Ok(SftpResponse::Done)
        }
        SftpRequest::DownloadDirectory {
            remote,
            local,
            progress,
            cancel,
        } => {
            download_directory(&sftp, &remote, &local, progress.as_ref(), &cancel).await?;
            Ok(SftpResponse::Done)
        }
        SftpRequest::Upload {
            local,
            remote,
            progress,
            cancel,
        } => {
            upload_file(sftp, transport, &local, &remote, progress.as_ref(), &cancel).await?;
            Ok(SftpResponse::Done)
        }
        SftpRequest::UploadDirectory {
            local,
            remote,
            progress,
            cancel,
        } => {
            upload_directory(sftp, transport, &local, &remote, progress.as_ref(), &cancel).await?;
            Ok(SftpResponse::Done)
        }
    }
}

async fn download_file(
    sftp: &SftpSession,
    remote: &str,
    local: &str,
    progress: &dyn ProgressSink,
    cancel: &CancelFlag,
) -> Result<()> {
    let expected_size = sftp.metadata(remote).await?.size;
    let total = expected_size.unwrap_or(0);
    let mut last_report = Instant::now();

    report_transfer_progress(progress, 0, total);
    let transferred = copy_remote_file(
        sftp,
        remote,
        Path::new(local),
        expected_size,
        cancel,
        |transferred| {
            if last_report.elapsed() >= TRANSFER_PROGRESS_INTERVAL {
                report_transfer_progress(progress, transferred, total);
                last_report = Instant::now();
            }
        },
    )
    .await?;
    report_transfer_progress(progress, transferred, total);
    Ok(())
}

struct SftpDownloadJob {
    remote: String,
    local: PathBuf,
    /// Size observed while planning the tree. `None` means the server did not
    /// report one; a reported size is checked before committing the file.
    expected_size: Option<u64>,
}

/// Removes a remote folder and everything under it, children before their
/// parent. Symlinks are unlinked rather than followed, so a link pointing at
/// another folder never lets the delete escape the tree the user confirmed.
async fn remove_remote_tree(
    sftp: &SftpSession,
    path: &str,
    progress: &dyn ProgressSink,
    cancel: &CancelFlag,
) -> Result<()> {
    // Iterative post-order walk: a deep tree must not grow the async stack.
    let mut reporter = ProgressReporter::begin(progress, 0);
    let mut removed = 0u64;
    let mut stack = vec![(path.to_string(), false)];
    while let Some((dir, visited)) = stack.pop() {
        cancel.check()?;
        if visited {
            sftp.remove_dir(dir).await?;
            removed += 1;
            reporter.update(removed);
            continue;
        }
        stack.push((dir.clone(), true));
        for entry in sftp.read_dir(dir.clone()).await? {
            cancel.check()?;
            let name = entry.file_name();
            if matches!(name.as_str(), "." | "..") {
                continue;
            }
            let child = join_remote(&dir, &name);
            let file_type = entry.file_type();
            if file_type.is_dir() && !file_type.is_symlink() {
                stack.push((child, false));
            } else {
                sftp.remove_file(child).await?;
                removed += 1;
                reporter.update(removed);
            }
        }
    }
    reporter.finish(removed);
    Ok(())
}

async fn download_directory(
    sftp: &SftpSession,
    remote: &str,
    local: &str,
    progress: &dyn ProgressSink,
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
            let mut size = entry.metadata().size;
            if file_type.is_symlink() {
                // Follow links to files; skip dangling links and links to
                // directories, which could loop back into an ancestor.
                match sftp.metadata(remote_child.clone()).await {
                    Ok(target) => {
                        file_type = target.file_type();
                        size = target.size;
                    }
                    Err(SftpError::Status(status))
                        if status.status_code == StatusCode::NoSuchFile =>
                    {
                        continue;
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
                total = total.checked_add(size.unwrap_or(0)).ok_or_else(|| {
                    AppError::new("remote folder is too large to report transfer progress")
                })?;
                files.push(SftpDownloadJob {
                    remote: remote_child,
                    local: local_child,
                    expected_size: size,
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
            file.expected_size,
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
    expected_size: Option<u64>,
    cancel: &CancelFlag,
    on_chunk: F,
) -> Result<u64>
where
    F: FnMut(u64),
{
    validate_local_file_target(local)?;
    let temporary = temporary_target(local)?;
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let result = async {
        let mut source = sftp.open(remote).await?;
        let mut target = options.open(&temporary).await?;
        let copied = copy_in_chunks(&mut source, &mut target, cancel, on_chunk).await?;
        if let Some(expected) = expected_size
            && copied != expected
        {
            return Err(AppError::new(format!(
                "remote file changed during download: expected {expected} bytes, received {copied}; \
                 the previous local file was kept"
            )));
        }
        target.flush().await?;
        source.close().await?;
        // sync_all turns a delayed disk error into a failed transfer before
        // the old file is moved aside.
        target.sync_all().await?;
        Ok::<u64, AppError>(copied)
    }
    .await;
    let transferred = match result {
        Ok(transferred) => transferred,
        Err(error) => {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error);
        }
    };

    let mut commit = LocalCommit::new(local);
    match tokio::task::spawn_blocking({
        let temporary = temporary.clone();
        let local = local.to_path_buf();
        move || commit.commit(&temporary, &local)
    })
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error);
        }
        Err(error) => {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(AppError::new(format!("local file commit failed: {error}")));
        }
    }
    Ok(transferred)
}

async fn upload_file(
    sftp: Arc<SftpSession>,
    transport: Option<Arc<SharedTransport>>,
    local: &str,
    remote: &str,
    progress: &dyn ProgressSink,
    cancel: &CancelFlag,
) -> Result<()> {
    let metadata = tokio::fs::metadata(local).await?;
    if !metadata.is_file() {
        return Err(AppError::new("only regular files can be uploaded"));
    }
    let total = metadata.len();
    let mut last_report = Instant::now();

    report_transfer_progress(progress, 0, total);
    let transferred = copy_local_file(
        sftp,
        transport,
        Path::new(local),
        remote,
        cancel,
        |transferred| {
            if last_report.elapsed() >= TRANSFER_PROGRESS_INTERVAL {
                report_transfer_progress(progress, transferred, total);
                last_report = Instant::now();
            }
        },
    )
    .await?;
    report_transfer_progress(progress, transferred, total);
    Ok(())
}

async fn upload_directory(
    sftp: Arc<SftpSession>,
    transport: Option<Arc<SharedTransport>>,
    local: &str,
    remote: &str,
    progress: &dyn ProgressSink,
    cancel: &CancelFlag,
) -> Result<()> {
    let local_root = PathBuf::from(local);
    let remote_root = remote.to_string();
    let plan = tokio::task::spawn_blocking(move || plan_local_upload(&local_root, &remote_root))
        .await
        .map_err(|error| AppError::new(format!("local folder scan failed: {error}")))??;

    for directory in &plan.directories {
        cancel.check()?;
        ensure_remote_directory(&sftp, directory).await?;
    }

    let mut reporter = ProgressReporter::begin(progress, plan.total);
    let mut transferred = 0_u64;
    for file in plan.files {
        let completed_before_file = transferred;
        let copied = copy_local_file(
            sftp.clone(),
            transport.clone(),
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
    sftp: Arc<SftpSession>,
    transport: Option<Arc<SharedTransport>>,
    local: &Path,
    remote: &str,
    cancel: &CancelFlag,
    on_chunk: F,
) -> Result<u64>
where
    F: FnMut(u64),
{
    let temporary = remote_temporary_target(remote)?;
    let backup = remote_backup_target(&temporary);
    let mut source = tokio::fs::File::open(local).await?;
    let mut target = sftp.create(&temporary).await?;
    let copied = copy_in_chunks(&mut source, &mut target, cancel, on_chunk).await;
    let transferred = match copied {
        Ok(transferred) => transferred,
        Err(error) => {
            let _ = target.shutdown().await;
            let _ = sftp.remove_file(&temporary).await;
            return Err(error.into());
        }
    };
    if let Err(error) = target.shutdown().await {
        let _ = sftp.remove_file(&temporary).await;
        return Err(error.into());
    }

    // Move the previous target aside and commit the complete file as one
    // cancellation-safe critical section. Closing a tab aborts ordinary
    // request tasks; doing this in a detached task and waiting on a one-shot
    // keeps the rename/rollback sequence alive even if our waiter is dropped.
    let commit_sftp = sftp.clone();
    let temporary_owned = temporary.clone();
    let remote_owned = remote.to_string();
    let (reply, committed) = tokio::sync::oneshot::channel::<Result<()>>();
    let backup_for_error = backup.clone();
    spawn_detached(async move {
        // Keep the authenticated transport alive until rename and rollback
        // finish, even if the closing session aborts its request task and
        // drops every other SharedTransport reference.
        let _transport = transport;
        let result = async {
            if let Ok(metadata) = commit_sftp.metadata(&remote_owned).await
                && metadata.is_dir()
            {
                let _ = commit_sftp.remove_file(&temporary_owned).await;
                return Err(AppError::new(format!(
                    "remote path is a folder, not a file: {remote_owned}"
                )));
            }

            let mut had_previous = false;
            match commit_sftp.rename(&remote_owned, &backup).await {
                Ok(()) => had_previous = true,
                Err(error @ SftpError::Status(_))
                    if matches!(
                        error,
                        SftpError::Status(ref status)
                            if status.status_code == StatusCode::NoSuchFile
                                || status.status_code == StatusCode::Failure
                    ) =>
                {
                    // A few servers use generic Failure for a missing source.
                    // Accept only after metadata confirms there is no old file.
                    match commit_sftp.metadata(&remote_owned).await {
                        Err(SftpError::Status(metadata))
                            if metadata.status_code == StatusCode::NoSuchFile => {}
                        _ => {
                            let _ = commit_sftp.remove_file(&temporary_owned).await;
                            return Err(AppError::new(format!(
                                "cannot move the previous remote file aside: {error}"
                            )));
                        }
                    }
                }
                Err(error) => {
                    let _ = commit_sftp.remove_file(&temporary_owned).await;
                    return Err(error.into());
                }
            }

            if let Err(error) = commit_sftp
                .rename(&temporary_owned, &remote_owned)
                .await
            {
                let restore_error = if had_previous {
                    commit_sftp.rename(&backup, &remote_owned).await.err()
                } else {
                    None
                };
                if restore_error.is_none() {
                    let _ = commit_sftp.remove_file(&temporary_owned).await;
                }
                return Err(AppError::new(match restore_error {
                    Some(restore) => format!(
                        "cannot replace {remote_owned}: {error}; restoring the previous file also failed: \
                         {restore}; the old file remains at {backup}"
                    ),
                    None => format!("cannot commit the uploaded file to {remote_owned}: {error}"),
                }));
            }
            if had_previous
                && let Err(error) = commit_sftp.remove_file(&backup).await
            {
                crate::log_error!("EdgeTerm: could not remove remote backup {backup}: {error}");
            }
            Ok(())
        }
        .await;
        let _ = reply.send(result);
    });
    match committed.await {
        Ok(Ok(())) => Ok(transferred),
        Ok(Err(error)) => Err(error),
        Err(_) => Err(AppError::new(format!(
            "remote commit task stopped; inspect {backup_for_error} before retrying {remote}"
        ))),
    }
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

fn report_transfer_progress(progress: &dyn ProgressSink, transferred: u64, total: u64) {
    progress.send(TransferProgress { transferred, total });
}

fn expand_tilde(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest).to_string_lossy().into_owned();
    }
    path.to_string()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
    use ring::hmac::{HMAC_SHA1_FOR_LEGACY_USE_ONLY, Key as HmacKey};
    use russh::keys::PublicKey;

    use super::{
        AuthPrompter, CancelFlag, Client, ConnectOutcome, Endpoint, Handle, HandshakeError, Hops,
        LEGACY_CIPHERS, LEGACY_KEX, LEGACY_MACS, ProgressSink, Prompt, SAVED_PASSWORD_REJECTED,
        SftpConnectOutcome, SftpRequest, SftpResponse, SharedTransport, SshTransports,
        TRANSFER_CHUNK_SIZE, TransferProgress, auth_failure, authenticate, client_config, connect,
        connect_on, connect_sftp, copy_in_chunks, ensure_sftp, handshake_failure,
        host_patterns_match, is_remote_filesystem_root, open_shell, pty_terminal_type,
        replace_host_key, run_sftp, saved_answer, verify_host_key,
    };
    use crate::model::{AuthKind, AuthPromptField, SessionKind, SessionProfile};
    use crate::session::auth::CannedAnswers;
    use parking_lot::Mutex;
    use russh::client;
    use russh::client::GexParams;
    use russh::kex::dh::groups::{DH_GROUP14, DhGroup};
    use russh::keys::PrivateKey;
    use russh::keys::ssh_key::LineEnding;
    use russh::keys::ssh_key::private::Ed25519Keypair;
    use russh::server::{Auth, Response};
    use russh::{AlgorithmKind, Names, Preferred, cipher, kex, mac};
    use russh::{ChannelMsg, MethodKind, MethodSet};
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::net::TcpListener;
    use tokio_util::sync::CancellationToken;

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
        // SAFETY: an `#[ignore]`d test documented to run alone; no other test
        // thread reads the environment concurrently.
        unsafe { std::env::set_var("HOME", &home) };
        // Both hops authenticate with a key; a server that asked anything
        // else would cancel rather than hang this test.
        let user = Mutex::new(CannedAnswers::default());
        let prompter = AuthPrompter::canned(&user);
        let cancel = CancellationToken::new();

        // A shell through the tunnel: what the shell prints comes back. The
        // marker is computed so the echoed command line cannot match it.
        let mut conn = match connect(
            &target,
            std::slice::from_ref(&jump),
            &prompter,
            &cancel,
            80,
            24,
        )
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
        let sftp = match connect_sftp(&target, std::slice::from_ref(&jump), &prompter, &cancel)
            .await
            .expect("sftp through the jump host")
        {
            SftpConnectOutcome::Ready(conn) => conn,
            SftpConnectOutcome::HostKeyChanged(change) => panic!("{}", change.message),
        };
        let mut slot = None;
        let session = ensure_sftp(&sftp.transport.handle, &mut slot)
            .await
            .expect("sftp subsystem");
        match run_sftp(session, SftpRequest::List { path: "/".into() }, None)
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
            &prompter,
            &cancel,
            80,
            24,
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
        // SAFETY: an `#[ignore]`d test documented to run alone; no other test
        // thread reads the environment concurrently.
        unsafe { std::env::set_var("HOME", &home) };
        let user = Mutex::new(CannedAnswers::default());
        let prompter = AuthPrompter::canned(&user);

        let cancel = CancellationToken::new();
        let sftp = match connect_sftp(&target, &[], &prompter, &cancel)
            .await
            .expect("sftp connection")
        {
            SftpConnectOutcome::Ready(conn) => conn,
            SftpConnectOutcome::HostKeyChanged(change) => panic!("{}", change.message),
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

        struct CancelOnSecondReport {
            reports: Arc<Mutex<u32>>,
            cancel: CancelFlag,
        }

        impl ProgressSink for CancelOnSecondReport {
            fn send(&self, _: TransferProgress) {
                let mut reports = self.reports.lock();
                *reports += 1;
                if *reports == 2 {
                    self.cancel.cancel();
                }
            }
        }

        let progress: Arc<dyn ProgressSink> = Arc::new(CancelOnSecondReport {
            reports: reports.clone(),
            cancel: cancel.clone(),
        });
        let outcome = run_sftp(
            session,
            SftpRequest::Download {
                remote,
                local: local.to_string_lossy().into_owned(),
                progress,
                cancel,
            },
            None,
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
    fn wildcard_and_tab_separated_keys_still_protect_the_host() {
        for entry in [
            format!("*.example.com\t{ED25519_A}"),
            format!("*.example.com   {ED25519_A}"),
        ] {
            let file = KnownHosts::new();
            file.write(&format!("{entry}\n"));
            let error = verify_host_key("db.example.com", 22, &key(ED25519_B), file.path())
                .expect_err("the matching old key must not be ignored");
            assert!(
                matches!(error, HandshakeError::HostKeyChanged { .. }),
                "{error:?}"
            );
            assert_eq!(
                file.entries().len(),
                1,
                "no second key was silently learned"
            );
        }
    }

    #[test]
    fn one_matching_record_accepts_even_if_another_differs() {
        let file = KnownHosts::new();
        file.write(&format!("{HOST} {ED25519_A}\n{HOST} {ED25519_B}\n"));
        verify_host_key(HOST, 22, &key(ED25519_B), file.path())
            .expect("a valid rotation record is not hidden by an older key");
    }

    #[test]
    fn revoked_record_wins_over_a_valid_pin() {
        let file = KnownHosts::new();
        file.write(&format!(
            "{HOST} {ED25519_A}\n@revoked {HOST} {ED25519_B}\n"
        ));
        let error = verify_host_key(HOST, 22, &key(ED25519_B), file.path())
            .expect_err("revocation overrides the other matching key");
        assert!(matches!(error, HandshakeError::Unverifiable(_)));
    }

    #[test]
    fn accepting_a_wildcard_change_does_not_unpin_other_hosts() {
        let file = KnownHosts::new();
        file.write(&format!("*.example.com {ED25519_A}\n"));
        replace_host_key("db.example.com", 22, &key(ED25519_B), file.path())
            .expect("replace only this host's trust decision");
        let contents = file.read();
        assert!(contents.contains("*.example.com,!db.example.com"));
        verify_host_key("web.example.com", 22, &key(ED25519_A), file.path())
            .expect("other hosts covered by the wildcard keep their old key");
        verify_host_key("db.example.com", 22, &key(ED25519_B), file.path())
            .expect("the accepted key works for this host");
        assert!(matches!(
            verify_host_key("db.example.com", 22, &key(ED25519_A), file.path()),
            Err(HandshakeError::HostKeyChanged { .. })
        ));
    }

    #[test]
    fn accepting_a_hashed_change_does_not_remove_other_hashed_hosts() {
        let file = KnownHosts::new();
        // Two independent HMAC patterns on one line, as ssh-keygen -H may
        // emit after hosts are merged. The first is a placeholder that does
        // not match HOST; it must survive verbatim even though we cannot tell
        // which host it hashes.
        let other = "|1|c2FsdHNhbHQ=|b3RoZXJoYXNo";
        let salt = b"salttarget";
        let target_salt = B64.encode(salt);
        let target_hash = B64.encode({
            use ring::hmac;
            let key = HmacKey::new(HMAC_SHA1_FOR_LEGACY_USE_ONLY, salt);
            hmac::sign(&key, HOST.as_bytes()).as_ref().to_vec()
        });
        let target = format!("|1|{target_salt}|{target_hash}");
        file.write(&format!("{other},{target} {ED25519_A}\n"));

        replace_host_key(HOST, 22, &key(ED25519_B), file.path()).expect("replace");
        let contents = file.read();
        assert!(
            contents.contains(other),
            "other hash was removed: {contents}"
        );
        assert!(contents.contains(&format!("!{HOST}")), "{contents}");
        assert!(contents.contains(HOST), "the accepted key was not recorded");
    }

    #[test]
    fn remote_root_spellings_are_all_recursive_delete_targets() {
        assert!(is_remote_filesystem_root("/"));
        assert!(is_remote_filesystem_root("//"));
        assert!(is_remote_filesystem_root("/./"));
        assert!(is_remote_filesystem_root("/tmp/.."));
        assert!(is_remote_filesystem_root("."));
        assert!(is_remote_filesystem_root(".."));
        assert!(is_remote_filesystem_root("foo/.."));
        assert!(is_remote_filesystem_root("../foo"));
        assert!(!is_remote_filesystem_root("/home"));
        assert!(!is_remote_filesystem_root("relative"));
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

    #[test]
    fn a_key_that_cannot_be_recorded_is_refused() {
        let dir = KnownHosts::new();
        // A regular file where the directory should be: opening `known_hosts`
        // answers "first contact", and recording it cannot succeed.
        let blocker = dir.path().with_file_name("blocker");
        std::fs::write(&blocker, b"").expect("write blocker");
        let unwritable = blocker.join("known_hosts");

        let error = verify_host_key(HOST, 22, &key(ED25519_A), &unwritable)
            .expect_err("a key nobody can record is not accepted");
        assert!(matches!(error, HandshakeError::Unrecorded(_)), "{error:?}");
    }

    #[test]
    fn an_entry_that_cannot_be_parsed_is_not_treated_as_a_new_host() {
        let file = KnownHosts::new();
        file.write(&format!("{HOST} not-an-openssh-key\n"));

        let error = verify_host_key(HOST, 22, &key(ED25519_A), file.path())
            .expect_err("a damaged entry must not disable the check");
        assert!(
            matches!(error, HandshakeError::Unverifiable(_)),
            "{error:?}"
        );
        assert_eq!(
            file.read(),
            format!("{HOST} not-an-openssh-key\n"),
            "nothing is appended to a file the check could not read"
        );
    }

    /// A `known_hosts` that is not valid text is refused rather than added
    /// to: russh reads it line by line and fails, so nothing is learned and
    /// whatever the file holds stays as written.
    #[test]
    fn a_file_that_is_not_text_is_not_read_as_a_new_host() {
        let file = KnownHosts::new();
        std::fs::write(
            file.path(),
            [
                b"\xff\xfe a note\n".as_slice(),
                format!("{HOST} \n").as_bytes(),
            ]
            .concat(),
        )
        .expect("write known_hosts");

        let error = verify_host_key(HOST, 22, &key(ED25519_A), file.path())
            .expect_err("a file nobody can parse must not be written to");
        assert!(
            matches!(error, HandshakeError::Unverifiable(_)),
            "{error:?}"
        );
    }

    /// The wildcard matcher decides whether a damaged line belongs to the
    /// host being connected to, so it has to read patterns the way OpenSSH
    /// writes them.
    #[test]
    fn host_patterns_match_like_openssh() {
        let matches = |pattern, host| host_patterns_match(pattern, host);
        assert!(matches("192.0.2.10", "192.0.2.10"));
        assert!(!matches("192.0.2.11", "192.0.2.10"));
        assert!(matches("*.example.com", "db.example.com"));
        assert!(matches("db?.example.com", "db1.example.com"));
        assert!(!matches("db?.example.com", "db12.example.com"));
        assert!(matches("*", "anything"));
        assert!(matches("*example*", "db.example.com"));
        assert!(matches("db.*.com", "db.example.com"));
        assert!(!matches("db.*.org", "db.example.com"));
        assert!(matches("*.example.com,!db.example.com", "web.example.com"));
        assert!(!matches("*.example.com,!db.example.com", "db.example.com"));
        assert!(
            matches("|1|not-base64|aGFzaA==", "192.0.2.10"),
            "a malformed hash cannot be dismissed as belonging to another host"
        );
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
            _cols: u32,
            _rows: u32,
            session: &mut russh::server::Session,
        ) -> std::result::Result<(), Self::Error> {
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

    /// Logs in to `address` the way a session does, and hands back the
    /// transport its sessions would share.
    async fn transport_to(address: SocketAddr, known_hosts: &Path) -> Arc<SharedTransport> {
        let mut handle = client::connect(
            Arc::new(client_config(&profile_for(address))),
            address,
            Client {
                host: "127.0.0.1".into(),
                port: address.port(),
                known_hosts: Some(known_hosts.to_path_buf()),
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
        Arc::new(SharedTransport {
            handle: Arc::new(handle),
            hops: Some(Hops(Vec::new())),
            endpoint: Endpoint::of(&profile_for(address)),
        })
    }

    /// What Duplicate Tab is for (issues #63, #73): the second
    /// terminal is another channel of the connection the first one logged in
    /// on, so a server behind MFA asks once however many tabs are opened on it.
    #[tokio::test]
    async fn a_duplicated_session_is_another_channel_of_the_same_connection() {
        let file = KnownHosts::new();
        let server = ShellServer::default();
        let address = serve_once(server.clone(), Preferred::default()).await;
        let profile = profile_for(address);

        let transport = transport_to(address, file.path()).await;
        let cancel = CancellationToken::new();
        let first = open_shell(transport.clone(), &profile, 80, 24, &cancel)
            .await
            .expect("the first shell");
        let second = connect_on(transport.clone(), &profile, &cancel, 80, 24)
            .await
            .expect("a second shell on the same connection");

        assert_eq!(*server.logins.lock(), 1, "the login happened once");
        assert_eq!(*server.sessions.lock(), 2, "each tab has its own channel");
        // Both sessions hold the same transport, so neither closing tab can
        // take the connection away from the other.
        assert!(Arc::ptr_eq(&first.transport(), &second.transport()));
        assert!(!transport.is_closed());

        // A profile that names another server never rides this connection,
        // however the request reached the backend: a shell somewhere other
        // than where the tab says is worse than logging in again.
        let mut elsewhere = profile.clone();
        elsewhere.host = Some("10.0.0.9".into());
        let refused = match connect_on(transport.clone(), &elsewhere, &cancel, 80, 24).await {
            Ok(_) => panic!("a profile for another server was let onto this connection"),
            Err(error) => error.to_string(),
        };
        assert!(refused.contains("different server"), "{refused}");
        assert_eq!(*server.sessions.lock(), 2, "nothing was opened for it");
    }

    /// The registry `open_session` looks a shared connection up in: it hands
    /// out the transports sessions are still holding, and nothing else.
    #[test]
    fn closing_a_connecting_session_cancels_exactly_its_generation() {
        let transports = SshTransports::default();
        let first = transports.begin_connect("one");
        assert!(!first.cancellation().is_cancelled());
        transports.cancel_connect("one", false);
        assert!(first.cancellation().is_cancelled());
        drop(first);
        assert!(!transports.connecting.lock().contains_key("one"));

        let old = transports.begin_connect("two");
        let new = transports.begin_connect("two");
        assert!(old.cancellation().is_cancelled());
        assert!(!new.cancellation().is_cancelled());
        drop(old);
        assert!(
            transports.connecting.lock().contains_key("two"),
            "an old attempt must not unregister its replacement"
        );
        drop(new);

        transports.cancel_connect("early", true);
        let early = transports.begin_connect("early");
        assert!(early.cancellation().is_cancelled());
        drop(early);
        let reconnect = transports.begin_connect("early");
        assert!(
            !reconnect.cancellation().is_cancelled(),
            "the early-close marker is consumed once"
        );
        drop(reconnect);
    }

    #[tokio::test]
    async fn the_registry_only_offers_connections_that_are_still_held() {
        let file = KnownHosts::new();
        let address = serve_once(ShellServer::default(), Preferred::default()).await;
        let transports = SshTransports::default();

        let transport = transport_to(address, file.path()).await;
        transports.register("first", &transport);
        assert!(transports.get("first").is_some());

        // A duplicate registers the same connection under its own id, so the
        // tab it was duplicated from can close without taking it down.
        transports.register("second", &transport);
        transports.forget("first");
        assert!(transports.get("first").is_none());
        assert!(transports.get("second").is_some());

        // Once the last session has let go there is nothing left to share:
        // a tab that asks for this connection dials its own instead.
        drop(transport);
        assert!(transports.get("second").is_none());
    }

    #[tokio::test]
    async fn closing_the_last_session_disconnects_the_transport() {
        let file = KnownHosts::new();
        let server = ShellServer::default();
        let address = serve_once(server.clone(), Preferred::default()).await;
        let profile = profile_for(address);

        let transport = transport_to(address, file.path()).await;
        let handle = transport.handle.clone();
        let cancel = CancellationToken::new();
        let shell = open_shell(transport.clone(), &profile, 80, 24, &cancel)
            .await
            .expect("open the shell");

        assert_eq!(*server.logins.lock(), 1, "the login happened once");
        assert_eq!(*server.sessions.lock(), 1, "one shell channel was opened");
        assert!(!handle.is_closed(), "the shell keeps its connection alive");

        // The connection is only the tabs' shared one; a closed tab does not
        // take it down while another still holds it.
        drop(shell);
        assert!(!handle.is_closed(), "the transport is still held");

        drop(transport);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !handle.is_closed() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("closing the last session disconnects the transport");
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
            _key: russh::server::VerifiedPublicKey<'_>,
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
            _key: &russh::keys::PublicKeyOrCertificate,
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
        let mut server_config = russh::server::Config::default();
        server_config.keys = vec![test_key(1)];
        server_config.auth_rejection_time = Duration::ZERO;
        server_config.preferred = preferred;
        let config = Arc::new(server_config);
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
            _key: &russh::keys::PublicKeyOrCertificate,
        ) -> std::result::Result<bool, Self::Error> {
            Ok(true)
        }

        async fn kex_done(
            &mut self,
            _shared_secret: Option<&[u8]>,
            names: &Names,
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

    /// A profile with the legacy algorithm opt-in on, for the old-device
    /// tests: without it the session refuses the SHA-1 stack outright.
    fn legacy_profile() -> SessionProfile {
        let mut profile = crate::tests::profile(SessionKind::Ssh);
        profile.legacy_compat = true;
        profile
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
            handshake_failure(&refused, false),
            "no key exchange method in common with the server, which offers only: \
             diffie-hellman-group14-sha1; the device speaks only algorithms \
             behind the legacy opt-in — tick \"Legacy device compatibility\" on \
             the session's SSH settings"
        );

        let names = connect_to_old_device(offered(), client_config(&legacy_profile()))
            .await
            .expect("EdgeTerm connects to the device");
        assert_eq!(names.kex, kex::DH_G14_SHA1);
        assert_eq!(names.client_cipher, cipher::AES_128_CBC);
        assert_eq!(names.client_mac, mac::HMAC_SHA1);
    }

    /// A server offering only what the legacy opt-in covers gets a hint
    /// naming the checkbox — but only when the session did not opt in, and
    /// only for kinds the opt-in actually extends.
    #[test]
    fn the_failure_message_hints_at_the_legacy_opt_in() {
        let legacy_only = russh::Error::NoCommonAlgo {
            kind: AlgorithmKind::Kex,
            ours: vec!["curve25519-sha256".into()],
            theirs: vec!["diffie-hellman-group14-sha1".into()],
        };
        let failure = handshake_failure(&legacy_only, false);
        assert!(failure.contains("Legacy device compatibility"), "{failure}");
        assert!(
            !handshake_failure(&legacy_only, true).contains("Legacy device compatibility"),
            "the session already opted in"
        );

        // A compression mismatch is out of the opt-in's scope: no hint even
        // though the device would be legacy-covered otherwise.
        let compression = russh::Error::NoCommonAlgo {
            kind: AlgorithmKind::Compression,
            ours: vec![],
            theirs: vec!["zlib@openssh.com".into()],
        };
        assert!(
            !handshake_failure(&compression, false).contains("Legacy device compatibility"),
            "{}",
            handshake_failure(&compression, false)
        );
    }

    /// A host key old firmware padded past RFC 4251's minimum is reported as
    /// "`mpint` encoding invalid", which points at nothing the user can
    /// change; the hint names the compatibility switch, and goes away once it
    /// is on.
    #[test]
    fn the_failure_message_hints_at_the_compatibility_switch_for_padded_keys() {
        let padded = russh::Error::SshKey(russh::keys::ssh_key::Error::Encoding(
            russh::keys::ssh_key::encoding::Error::MpintEncoding,
        ));
        let failure = handshake_failure(&padded, false);
        assert!(failure.contains("Legacy device compatibility"), "{failure}");
        assert!(
            !handshake_failure(&padded, true).contains("Legacy device compatibility"),
            "the session already opted in"
        );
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
        let names = connect_to_old_device(offered(), client_config(&legacy_profile()))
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

        let mut asking_for_3072_bits = client::Config::default();
        asking_for_3072_bits.preferred = client_config(&legacy_profile()).preferred;
        assert!(
            connect_to_old_device(offered(), asking_for_3072_bits)
                .await
                .is_err(),
            "a 2048-bit group is refused under russh's default floor"
        );
        let names = connect_to_old_device(offered(), client_config(&legacy_profile()))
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
                client_config(&legacy_profile()).preferred.kex.as_ref(),
                &[kex::EXTENSION_SUPPORT_AS_SERVER],
            ]
            .concat()
            .into(),
            ..client_config(&legacy_profile()).preferred
        };
        let names = connect_to_old_device(offered, client_config(&legacy_profile()))
            .await
            .expect("connects");
        assert!(!LEGACY_KEX.contains(&names.kex), "{names:?}");
        assert!(!LEGACY_CIPHERS.contains(&names.client_cipher), "{names:?}");
        assert!(!LEGACY_MACS.contains(&names.client_mac), "{names:?}");
    }

    /// A strict session — no opt-in — refuses a SHA-1-only device outright:
    /// the legacy stack is only offered when the profile asks for it.
    #[tokio::test]
    async fn a_strict_session_refuses_a_device_that_only_speaks_legacy() {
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
        assert!(
            connect_to_old_device(
                offered(),
                client_config(&crate::tests::profile(SessionKind::Ssh))
            )
            .await
            .is_err(),
            "the modern set alone must not reach a SHA-1-only device"
        );
    }

    /// The strict host key list drops russh's trailing SHA-1 `ssh-rsa`
    /// signature; the legacy opt-in brings it back.
    #[test]
    fn the_host_key_list_gates_ssh_rsa_on_the_legacy_opt_in() {
        use russh::keys::Algorithm;
        let strict = client_config(&crate::tests::profile(SessionKind::Ssh));
        assert!(
            !strict
                .preferred
                .key
                .contains(&Algorithm::Rsa { hash: None })
        );
        assert!(
            client_config(&legacy_profile())
                .preferred
                .key
                .contains(&Algorithm::Rsa { hash: None })
        );
    }

    /// A device behind the legacy opt-in is asked for a terminal type its SSH
    /// server understands: some old switches fail the login outright when the
    /// PTY asks for a 256-colour terminal.
    #[test]
    fn a_legacy_device_is_asked_for_a_plain_terminal_type() {
        assert_eq!(
            pty_terminal_type(&crate::tests::profile(SessionKind::Ssh)),
            "xterm-256color"
        );
        assert_eq!(pty_terminal_type(&legacy_profile()), "xterm");
    }

    /// EdgeTerm spells out its own lists, so a russh upgrade that adds an
    /// algorithm to its defaults must not slip by unoffered.
    #[test]
    fn every_algorithm_russh_offers_by_default_is_still_offered() {
        // The legacy opt-in is the superset: the strict list deliberately
        // drops russh's trailing `ssh-rsa`, the SHA-1 host key signature.
        let ours = client_config(&legacy_profile()).preferred;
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
}
