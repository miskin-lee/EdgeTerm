use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use parking_lot::Mutex;
use ring::rand::SecureRandom;
use ring::{aead, hkdf};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};
use crate::model::{
    APP_DATA_APP, APP_DATA_EXTENSION, APP_DATA_FORMAT, AppData, AuthKind, CommandHistoryEntry,
    CommandScope, DataSummary, MAX_JUMP_HOPS, SavedCommand, SessionGroup, SessionKind,
    SessionProfile, Theme,
};

const MAX_SAVED_COMMANDS: usize = 1000;
const MAX_COMMAND_HISTORY: usize = 5000;
const MAX_HISTORY_COMMAND_LEN: usize = 500;

/// Secrets are kept separately from the public session profiles.  This avoids
/// returning them to the webview while still allowing a saved session to be
/// reopened after an application restart without asking the OS credential
/// store for permission.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredSecrets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    passphrase: Option<String>,
}

/// `credentials.json` on disk: the secret map sealed with a key bound to this
/// machine and user account (`VaultKey`). Every field is required, so a plain
/// map never parses as an envelope and vice versa (see `CredentialsFile`).
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EncryptedCredentials {
    /// Marker so a human (or a grep) can tell the two layouts apart.
    encrypted: bool,
    kdf: String,
    cipher: String,
    salt: String,
    nonce: String,
    ciphertext: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum CredentialsFile {
    Encrypted(EncryptedCredentials),
    Plain(HashMap<String, StoredSecrets>),
}

const VAULT_KDF: &str = "hkdf-sha256";
const VAULT_CIPHER: &str = "chacha20-poly1305";
const VAULT_INFO: &[u8] = b"EdgeTerm credentials.json v1";
const VAULT_SALT_LEN: usize = 16;
const VAULT_KEY_LEN: usize = 32;
const VAULT_NONCE_LEN: usize = 12;

/// The key `credentials.json` is sealed with. It is derived — never stored —
/// from the machine id and the account name (`machine_key_material`) plus a
/// random salt kept in the file, so a copy of the file is useless on another
/// machine or account, yet it opens without any prompt on this one. Anything
/// running as this user on this machine can derive the same key: this
/// protects the file at rest, not against a compromised account.
struct VaultKey {
    key: [u8; VAULT_KEY_LEN],
    salt: Vec<u8>,
}

impl VaultKey {
    fn fresh() -> Self {
        let mut salt = vec![0u8; VAULT_SALT_LEN];
        // A failing system RNG means the OS has no entropy source at all;
        // nothing else in the app (SSH included) would work either.
        ring::rand::SystemRandom::new()
            .fill(&mut salt)
            .expect("system random number generator");
        Self::from_salt(salt)
    }

    fn from_salt(salt: Vec<u8>) -> Self {
        let mut key = [0u8; VAULT_KEY_LEN];
        hkdf::Salt::new(hkdf::HKDF_SHA256, &salt)
            .extract(machine_key_material())
            .expand(&[VAULT_INFO], hkdf::HKDF_SHA256)
            .and_then(|okm| okm.fill(&mut key))
            .expect("HKDF output length matches the key length");
        VaultKey { key, salt }
    }
}

/// What the vault key is derived from, computed once per process: an app
/// constant, the OS machine id and the account name. Without a machine id
/// (unusual: a stripped-down container) the key is bound to the account only.
fn machine_key_material() -> &'static [u8] {
    static MATERIAL: OnceLock<Vec<u8>> = OnceLock::new();
    MATERIAL.get_or_init(|| {
        let machine = machine_id().unwrap_or_else(|| {
            crate::log_error!(
                "EdgeTerm: no machine id available; credentials are bound to the user name only"
            );
            String::new()
        });
        let user = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_default();
        format!("EdgeTerm\0{machine}\0{user}").into_bytes()
    })
}

/// `IOPlatformUUID`, set at manufacture and stable across OS reinstalls.
#[cfg(target_os = "macos")]
fn machine_id() -> Option<String> {
    let output = std::process::Command::new("ioreg")
        .args(["-rd1", "-c", "IOPlatformExpertDevice"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .find(|line| line.contains("IOPlatformUUID"))
        .and_then(|line| line.rsplit('"').nth(1))
        .map(str::to_string)
        .filter(|id| !id.is_empty())
}

/// `HKLM\SOFTWARE\Microsoft\Cryptography\MachineGuid`, generated at
/// Windows installation.
#[cfg(windows)]
fn machine_id() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};

    let subkey: Vec<u16> = "SOFTWARE\\Microsoft\\Cryptography\0"
        .encode_utf16()
        .collect();
    let value: Vec<u16> = "MachineGuid\0".encode_utf16().collect();
    let mut buffer = [0u16; 128];
    let mut size = (buffer.len() * std::mem::size_of::<u16>()) as u32;
    // SAFETY: every pointer refers to a live local buffer or NUL-terminated
    // string, and `size` carries the buffer's byte length.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    let chars = (size as usize / std::mem::size_of::<u16>()).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..chars]);
    let id = text.trim_end_matches('\0').trim().to_string();
    (!id.is_empty()).then_some(id)
}

/// systemd's `/etc/machine-id`, with the D-Bus copy as a fallback.
#[cfg(target_os = "linux")]
fn machine_id() -> Option<String> {
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .map(|raw| raw.trim().to_string())
        .filter(|id| !id.is_empty())
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn machine_id() -> Option<String> {
    None
}

/// Session profiles, remembered SSH/SFTP/FTP credentials, and Sender commands persisted
/// in the application config directory.
///
/// `sessions.json` never contains credentials and is safe to return to the UI.
/// `credentials.json` is readable only by the current OS user, is sealed with
/// a key bound to this machine and account (`VaultKey`) and is consulted
/// solely while opening a saved session.  Keeping credentials app-local avoids
/// the macOS Keychain authorization dialog that otherwise reappears when an
/// unsigned development build changes identity between restarts.
/// `session_groups.json` holds the user-defined folders of the Session panel;
/// it is a separate file so older builds keep reading `sessions.json` as a
/// plain profile list.
/// `sender_commands.json` keeps reusable Sender tags across restarts and upgrades.
/// `command_history.json` remembers executed commands for inline suggestions;
/// like credentials it may contain sensitive text, so it is owner-only too.
pub struct Store {
    /// Set when an existing file could not be read/decrypted. The original
    /// is moved aside before normal writes are allowed, so an empty in-memory
    /// default can never atomically replace it without a recovery copy.
    recovery_warnings: Mutex<Vec<String>>,
    path: PathBuf,
    credentials_path: PathBuf,
    groups_path: PathBuf,
    sender_commands_path: PathBuf,
    command_history_path: PathBuf,
    profiles: Mutex<Vec<SessionProfile>>,
    credentials: Mutex<HashMap<String, StoredSecrets>>,
    vault_key: VaultKey,
    groups: Mutex<Vec<SessionGroup>>,
    sender_commands: Mutex<Vec<SavedCommand>>,
    command_history: Mutex<Vec<CommandHistoryEntry>>,
    /// Every file above is written through this thread; see `Writer`.
    writer: Writer,
}

impl Store {
    pub fn load() -> Self {
        Self::load_from(config_path())
    }

    pub fn load_from(path: PathBuf) -> Self {
        let mut recovery_warnings = Vec::new();
        let mut profiles: Vec<SessionProfile> =
            read_json_or_recover(&path, &mut recovery_warnings).unwrap_or_default();
        // Older files may have contained credentials. Move them into the
        // private credential map when loading, then keep the UI copy redacted.
        let mut reseal = false;
        let credentials_path = credentials_path_for(&path);
        let credential_file: Option<CredentialsFile> =
            read_json_or_recover(&credentials_path, &mut recovery_warnings);
        let (mut credentials, vault_key) = match credential_file {
            Some(CredentialsFile::Encrypted(envelope)) => match open_credentials(&envelope) {
                Ok(opened) => opened,
                Err(error) => {
                    crate::log_error!("EdgeTerm: {error}; saved passwords are unavailable");
                    quarantine_unreadable(&credentials_path, &mut recovery_warnings);
                    (HashMap::new(), VaultKey::fresh())
                }
            },
            // Written before sealing existed: seal it now rather than leave
            // the clear text around until the next save.
            Some(CredentialsFile::Plain(map)) => {
                reseal = !map.is_empty();
                (map, VaultKey::fresh())
            }
            None => (HashMap::new(), VaultKey::fresh()),
        };
        let groups_path = groups_path_for(&path);
        let groups = read_json_or_recover(&groups_path, &mut recovery_warnings).unwrap_or_default();
        let sender_commands_path = sender_commands_path_for(&path);
        let sender_commands =
            read_json_or_recover(&sender_commands_path, &mut recovery_warnings).unwrap_or_default();
        let command_history_path = command_history_path_for(&path);
        let command_history =
            read_json_or_recover(&command_history_path, &mut recovery_warnings).unwrap_or_default();
        let mut imported_legacy_credentials = false;
        for profile in &mut profiles {
            // Profiles saved before the two compatibility switches were merged
            // still carry them separately; fold both into one.
            profile.fold_legacy_compat();
            if profile.password.is_some() || profile.passphrase.is_some() {
                credentials.insert(
                    profile.id.clone(),
                    StoredSecrets {
                        password: profile.password.take(),
                        passphrase: profile.passphrase.take(),
                    },
                );
                imported_legacy_credentials = true;
            }
            profile.password = None;
            profile.passphrase = None;
        }

        let store = Store {
            recovery_warnings: Mutex::new(recovery_warnings),
            credentials_path,
            groups_path,
            sender_commands_path,
            command_history_path,
            path,
            profiles: Mutex::new(profiles),
            credentials: Mutex::new(credentials),
            vault_key,
            groups: Mutex::new(groups),
            sender_commands: Mutex::new(sender_commands),
            command_history: Mutex::new(command_history),
            writer: Writer::new(),
        };
        if imported_legacy_credentials || reseal {
            // Best effort migration. A later explicit save will surface any
            // filesystem error to the caller.
            if let Err(error) = store.persist() {
                crate::log_error!("EdgeTerm: could not persist the migrated store: {error}");
            }
        }
        store
    }

    pub fn list(&self) -> Vec<SessionProfile> {
        self.profiles.lock().clone()
    }

    /// Startup recovery notices for the UI. These are intentionally explicit:
    /// a damaged store must not look like an empty-but-healthy configuration.
    pub fn recovery_warnings(&self) -> Vec<String> {
        self.recovery_warnings.lock().clone()
    }

    pub fn get(&self, id: &str) -> Result<Option<SessionProfile>> {
        let profile = self.profiles.lock().iter().find(|p| p.id == id).cloned();
        Ok(profile.map(|mut profile| {
            if let Some(stored) = self.credentials.lock().get(id) {
                if matches!(profile.kind, SessionKind::Ftp | SessionKind::Telnet) {
                    profile.password = stored.password.clone();
                } else {
                    match profile.auth.unwrap_or_default() {
                        AuthKind::Password => profile.password = stored.password.clone(),
                        AuthKind::PublicKey => profile.passphrase = stored.passphrase.clone(),
                        AuthKind::Agent => {}
                    }
                }
            }
            profile
        }))
    }

    /// The jump hosts `profile` is tunnelled through, first hop first, each
    /// carrying its stored credentials. Follows `jump_profile_id` outward from
    /// the profile until a session with no jump host is reached. A jump
    /// session that no longer exists, is not an SSH transport, or leads round
    /// in a circle is an error: silently connecting directly instead could
    /// reach a different machine of the same name on another network.
    pub fn jump_chain(&self, profile: &SessionProfile) -> Result<Vec<SessionProfile>> {
        let mut hops = Vec::new();
        let mut visited = HashSet::new();
        if !profile.id.is_empty() {
            visited.insert(profile.id.clone());
        }
        let mut next = profile.jump_profile_id.clone();
        while let Some(id) = next {
            if !visited.insert(id.clone()) {
                return Err(AppError::new("the jump host chain loops back on itself"));
            }
            if hops.len() == MAX_JUMP_HOPS {
                return Err(AppError::new(format!(
                    "the jump host chain is longer than {MAX_JUMP_HOPS} hops"
                )));
            }
            let hop = self
                .get(&id)?
                .ok_or_else(|| AppError::new("the jump host session no longer exists"))?;
            if !hop.is_ssh_transport() {
                return Err(AppError::new(format!(
                    "the jump host session \"{}\" is not an SSH session",
                    hop.name
                )));
            }
            next = hop.jump_profile_id.clone();
            hops.push(hop);
        }
        hops.reverse();
        Ok(hops)
    }

    pub fn save(&self, mut profile: SessionProfile) -> Result<SessionProfile> {
        if profile.id.is_empty() {
            profile.id = uuid::Uuid::new_v4().to_string();
        }
        // Editing a profile keeps its id, but the saved secret is scoped to
        // the endpoint, protocol, authentication and key. Changing any of
        // those must not reuse a password for a different host/user or send
        // an SSH secret to a Telnet prompt. A newly typed secret is applied
        // by `sync_secrets` below after the old one is removed.
        let previous = self
            .profiles
            .lock()
            .iter()
            .find(|p| p.id == profile.id)
            .cloned();
        if previous.is_some_and(|old| !secrets_can_move_between(&old, &profile)) {
            self.credentials.lock().remove(&profile.id);
        }
        sync_secrets(&profile, &mut self.credentials.lock());
        profile.password = None;
        profile.passphrase = None;

        // A jump host is another saved SSH transport. A reference that points
        // nowhere (the jump session was deleted, or the kind was switched away
        // from SSH in the editor) is dropped like a stale group id; a chain
        // that would loop back through this profile is refused outright.
        if let Some(jump_id) = profile.jump_profile_id.clone() {
            let exists = self
                .profiles
                .lock()
                .iter()
                .any(|p| p.id == jump_id && p.is_ssh_transport());
            if jump_id.is_empty() || !exists || !profile.is_ssh_transport() {
                profile.jump_profile_id = None;
            } else {
                self.jump_chain(&profile)?;
            }
        }

        // A stale or foreign group id (deleted group, category switched in the
        // editor) must not strand the profile: fall back to the section root.
        if let Some(group_id) = &profile.group_id {
            let valid = self.groups.lock().iter().any(|group| {
                &group.id == group_id && same_group_category(group.kind, profile.kind)
            });
            if !valid {
                profile.group_id = None;
            }
        }

        {
            let mut profiles = self.profiles.lock();
            match profiles.iter_mut().find(|p| p.id == profile.id) {
                Some(existing) => *existing = profile.clone(),
                None => profiles.push(profile.clone()),
            }
        }
        self.persist()?;
        Ok(profile)
    }

    /// Saves a copy of a profile under a new id and a free "(copy)" name,
    /// listed right after the original. Its stored password / passphrase is
    /// copied here because the webview never sees them; the Sender commands
    /// scoped to the original stay with the original.
    pub fn duplicate(&self, id: &str) -> Result<SessionProfile> {
        let copy = {
            let mut profiles = self.profiles.lock();
            let index = profiles
                .iter()
                .position(|p| p.id == id)
                .ok_or_else(|| AppError::new("the session no longer exists"))?;
            let mut copy = profiles[index].clone();
            copy.id = uuid::Uuid::new_v4().to_string();
            copy.name = copy_name(&copy.name, |name| profiles.iter().any(|p| p.name == name));
            profiles.insert(index + 1, copy.clone());
            copy
        };
        {
            let mut credentials = self.credentials.lock();
            if let Some(secrets) = credentials.get(id).cloned() {
                credentials.insert(copy.id.clone(), secrets);
            }
        }
        self.persist()?;
        Ok(copy)
    }

    /// Removes a profile together with everything that belongs to it: its
    /// stored credentials and the Sender commands scoped to it alone.
    pub fn delete(&self, id: &str) -> Result<()> {
        self.credentials.lock().remove(id);
        self.profiles.lock().retain(|p| p.id != id);
        self.persist()?;

        let removed_commands = {
            let mut commands = self.sender_commands.lock();
            let before = commands.len();
            commands.retain(
                |command| !matches!(&command.scope, CommandScope::Profile { id: scoped } if scoped == id),
            );
            commands.len() != before
        };
        if removed_commands {
            self.persist_sender_commands()?;
        }
        Ok(())
    }

    pub fn list_groups(&self) -> Vec<SessionGroup> {
        self.groups.lock().clone()
    }

    /// Creates or renames / re-parents a group. The parent must be an
    /// existing group of the same kind and must not be the group itself or
    /// one of its descendants, so the tree can never form a cycle.
    pub fn save_group(&self, mut group: SessionGroup) -> Result<SessionGroup> {
        group.name = group.name.trim().to_string();
        if group.name.is_empty() {
            return Err(AppError::new("group name cannot be empty"));
        }
        if group.id.is_empty() {
            group.id = uuid::Uuid::new_v4().to_string();
        }
        if group.parent_id.as_deref() == Some("") {
            group.parent_id = None;
        }

        {
            let mut groups = self.groups.lock();
            if let Some(existing) = groups.iter().find(|g| g.id == group.id)
                && !same_group_category(existing.kind, group.kind)
            {
                return Err(AppError::new("a group cannot change its session kind"));
            }
            if let Some(parent_id) = &group.parent_id {
                if *parent_id == group.id {
                    return Err(AppError::new("a group cannot contain itself"));
                }
                match groups.iter().find(|g| &g.id == parent_id) {
                    None => return Err(AppError::new("parent group does not exist")),
                    Some(parent) if !same_group_category(parent.kind, group.kind) => {
                        return Err(AppError::new(
                            "a group can only be nested under a group of the same session kind",
                        ));
                    }
                    Some(_) => {}
                }
                if subtree_ids(&groups, &group.id).contains(parent_id) {
                    return Err(AppError::new(
                        "a group cannot be moved into one of its own subgroups",
                    ));
                }
            }
            match groups.iter_mut().find(|g| g.id == group.id) {
                Some(existing) => *existing = group.clone(),
                None => groups.push(group.clone()),
            }
        }
        self.persist_groups()?;
        Ok(group)
    }

    /// Removes a group with everything in it: the groups nested below it,
    /// the profiles in any of them (with their credentials) and the Sender
    /// commands scoped to any of those groups or profiles.
    pub fn delete_group(&self, id: &str) -> Result<()> {
        let removed_groups = {
            let mut groups = self.groups.lock();
            if !groups.iter().any(|g| g.id == id) {
                return Ok(());
            }
            let removed = subtree_ids(&groups, id);
            groups.retain(|g| !removed.contains(&g.id));
            removed
        };
        self.persist_groups()?;

        let removed_profiles: Vec<String> = {
            let mut profiles = self.profiles.lock();
            let removed: Vec<String> = profiles
                .iter()
                .filter(|p| {
                    p.group_id
                        .as_ref()
                        .is_some_and(|group_id| removed_groups.contains(group_id))
                })
                .map(|p| p.id.clone())
                .collect();
            profiles.retain(|p| !removed.contains(&p.id));
            removed
        };
        if !removed_profiles.is_empty() {
            let mut credentials = self.credentials.lock();
            for profile_id in &removed_profiles {
                credentials.remove(profile_id);
            }
            drop(credentials);
            self.persist()?;
        }

        let removed_commands = {
            let mut commands = self.sender_commands.lock();
            let before = commands.len();
            commands.retain(|command| match &command.scope {
                CommandScope::Group { id } => !removed_groups.contains(id),
                CommandScope::Profile { id } => !removed_profiles.contains(id),
                CommandScope::Global | CommandScope::Kind { .. } => true,
            });
            commands.len() != before
        };
        if removed_commands {
            self.persist_sender_commands()?;
        }
        Ok(())
    }

    pub fn list_sender_commands(&self) -> Vec<SavedCommand> {
        self.sender_commands.lock().clone()
    }

    /// Creates or updates a Sender command. A scope pointing at a group or
    /// profile that does not exist falls back to `Global`, the one level that
    /// always exists.
    pub fn save_sender_command(&self, mut command: SavedCommand) -> Result<SavedCommand> {
        if command.id.is_empty() {
            command.id = uuid::Uuid::new_v4().to_string();
        }
        command.scope = self.resolve_scope(command.scope);

        {
            let mut commands = self.sender_commands.lock();
            if let Some(index) = commands.iter().position(|saved| saved.id == command.id) {
                commands[index] = command.clone();
            } else if commands.len() < MAX_SAVED_COMMANDS {
                commands.push(command.clone());
            } else {
                return Err(AppError::new(format!(
                    "saved command limit is {MAX_SAVED_COMMANDS}"
                )));
            }
        }
        self.persist_sender_commands()?;
        Ok(command)
    }

    pub fn delete_sender_command(&self, id: &str) -> Result<()> {
        self.sender_commands
            .lock()
            .retain(|command| command.id != id);
        self.persist_sender_commands()
    }

    fn resolve_scope(&self, scope: CommandScope) -> CommandScope {
        let exists = match &scope {
            CommandScope::Global | CommandScope::Kind { .. } => true,
            CommandScope::Group { id } => self.groups.lock().iter().any(|g| &g.id == id),
            CommandScope::Profile { id } => self.profiles.lock().iter().any(|p| &p.id == id),
        };
        if exists { scope } else { CommandScope::Global }
    }

    pub fn list_command_history(&self) -> Vec<CommandHistoryEntry> {
        self.command_history.lock().clone()
    }

    pub fn record_command(&self, command: &str, host: &str) -> Result<()> {
        let command = command.trim_end();
        if command.is_empty() || command.len() > MAX_HISTORY_COMMAND_LEN {
            return Ok(());
        }
        {
            let mut entries = self.command_history.lock();
            let existing = entries
                .iter_mut()
                .find(|entry| entry.command == command && entry.host == host);
            match existing {
                Some(entry) => {
                    entry.count = entry.count.saturating_add(1);
                    entry.last_used = unix_millis();
                }
                None => {
                    entries.push(CommandHistoryEntry {
                        command: command.to_string(),
                        host: host.to_string(),
                        count: 1,
                        last_used: unix_millis(),
                    });
                    if entries.len() > MAX_COMMAND_HISTORY {
                        // Evict the least recently used entry, not the oldest
                        // insertion: a daily-driver command must never fall out
                        // just because it was learned early.
                        if let Some(oldest) = entries
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, entry)| entry.last_used)
                            .map(|(index, _)| index)
                        {
                            entries.remove(oldest);
                        }
                    }
                }
            }
        }
        self.persist_command_history()
    }

    /// Forgets `command` on every host: suggestions are deduplicated by text,
    /// so leaving another host's copy would bring the row straight back.
    pub fn delete_command_history(&self, command: &str) -> Result<()> {
        {
            let mut entries = self.command_history.lock();
            let before = entries.len();
            entries.retain(|entry| entry.command != command);
            if entries.len() == before {
                return Ok(());
            }
        }
        self.persist_command_history()
    }

    pub fn clear_command_history(&self) -> Result<()> {
        self.command_history.lock().clear();
        self.persist_command_history()
    }

    /// Everything the backend contributes to a data export: saved sessions,
    /// their groups and Sender tags. Profiles are already credential-free in
    /// memory; `redact_profile` guards against that ever changing. The
    /// caller fills in the frontend's settings and the timestamp.
    pub fn snapshot(&self) -> AppData {
        AppData {
            app: APP_DATA_APP.to_string(),
            format: APP_DATA_FORMAT,
            exported_at: None,
            settings: None,
            profiles: self
                .profiles
                .lock()
                .iter()
                .cloned()
                .map(redact_profile)
                .collect(),
            groups: self.groups.lock().clone(),
            sender_commands: self.sender_commands.lock().clone(),
        }
    }

    /// Merges an exported file into the store. Entries are matched by id: a
    /// known id replaces the local entry, everything else is added, and
    /// nothing local is deleted. Credentials in the file are ignored — an
    /// export never carries any, so a value here was hand-written — and
    /// `credentials.json` keeps whatever it already holds for a replaced
    /// profile. Group parents and profile group ids that point nowhere, to a
    /// group of another kind or around a cycle are detached so the Session
    /// panel tree stays finite.
    pub fn import_data(&self, data: AppData) -> Result<DataSummary> {
        validate_app_data(&data)?;
        let mut summary = DataSummary::default();

        {
            let mut groups = self.groups.lock();
            for mut group in data.groups {
                group.name = group.name.trim().to_string();
                if group.name.is_empty() {
                    continue;
                }
                if group.id.is_empty() {
                    group.id = uuid::Uuid::new_v4().to_string();
                }
                if group.parent_id.as_deref() == Some("") {
                    group.parent_id = None;
                }
                match groups.iter_mut().find(|g| g.id == group.id) {
                    // A group cannot change category: its profiles would no
                    // longer belong under it.
                    Some(existing) if !same_group_category(existing.kind, group.kind) => continue,
                    Some(existing) => *existing = group,
                    None => groups.push(group),
                }
                summary.groups += 1;
            }
            detach_invalid_parents(&mut groups);
        }

        {
            let groups = self.groups.lock().clone();
            let mut profiles = self.profiles.lock();
            for profile in data.profiles {
                let mut profile = redact_profile(profile);
                // An export from before the switch was merged names it twice.
                profile.fold_legacy_compat();
                if profile.id.is_empty() {
                    profile.id = uuid::Uuid::new_v4().to_string();
                }
                if let Some(group_id) = &profile.group_id {
                    let valid = groups.iter().any(|group| {
                        &group.id == group_id && same_group_category(group.kind, profile.kind)
                    });
                    if !valid {
                        profile.group_id = None;
                    }
                }
                match profiles.iter_mut().find(|p| p.id == profile.id) {
                    Some(existing) => {
                        if !secrets_can_move_between(existing, &profile) {
                            self.credentials.lock().remove(&profile.id);
                        }
                        *existing = profile;
                    }
                    None => profiles.push(profile),
                }
                summary.profiles += 1;
            }
        }

        {
            // Groups and profiles are in place by now, so a scope can be
            // checked against the merged lists.
            let resolved: Vec<SavedCommand> = data
                .sender_commands
                .into_iter()
                .map(|mut command| {
                    command.scope = self.resolve_scope(command.scope);
                    command
                })
                .collect();
            let mut commands = self.sender_commands.lock();
            for mut command in resolved {
                if command.id.is_empty() {
                    command.id = uuid::Uuid::new_v4().to_string();
                }
                if let Some(index) = commands.iter().position(|saved| saved.id == command.id) {
                    commands[index] = command;
                } else if commands.len() < MAX_SAVED_COMMANDS {
                    commands.push(command);
                } else {
                    summary.skipped_sender_commands += 1;
                    continue;
                }
                summary.sender_commands += 1;
            }
        }

        self.persist_groups()?;
        self.persist()?;
        self.persist_sender_commands()?;
        Ok(summary)
    }

    // --- persistence ----------------------------------------------------------

    /// Waits until every queued store write has reached disk. Writes are
    /// asynchronous so saving never blocks the UI thread; call this when
    /// shutting down.
    pub fn flush(&self) {
        self.writer.flush();
    }

    fn persist(&self) -> Result<()> {
        ensure_recovery_writes_allowed(&self.path, &self.recovery_warnings)?;
        let parent = self
            .path
            .parent()
            .ok_or_else(|| AppError::new("config directory has no parent"))?;
        std::fs::create_dir_all(parent)?;

        let profiles = serde_json::to_string_pretty(&*self.profiles.lock())?;
        self.writer.write(&self.path, profiles)?;
        self.persist_credentials()
    }

    fn persist_credentials(&self) -> Result<()> {
        ensure_recovery_writes_allowed(&self.credentials_path, &self.recovery_warnings)?;
        let plaintext = serde_json::to_vec(&*self.credentials.lock())?;
        let envelope = seal_credentials(&self.vault_key, &plaintext)?;
        self.writer.write(
            &self.credentials_path,
            serde_json::to_string_pretty(&envelope)?,
        )
    }

    fn persist_groups(&self) -> Result<()> {
        ensure_recovery_writes_allowed(&self.groups_path, &self.recovery_warnings)?;
        let parent = self
            .groups_path
            .parent()
            .ok_or_else(|| AppError::new("config directory has no parent"))?;
        std::fs::create_dir_all(parent)?;

        let groups = serde_json::to_string_pretty(&*self.groups.lock())?;
        self.writer.write(&self.groups_path, groups)
    }

    fn persist_sender_commands(&self) -> Result<()> {
        ensure_recovery_writes_allowed(&self.sender_commands_path, &self.recovery_warnings)?;
        let parent = self
            .sender_commands_path
            .parent()
            .ok_or_else(|| AppError::new("config directory has no parent"))?;
        std::fs::create_dir_all(parent)?;

        let commands = serde_json::to_string_pretty(&*self.sender_commands.lock())?;
        self.writer.write(&self.sender_commands_path, commands)
    }

    fn persist_command_history(&self) -> Result<()> {
        ensure_recovery_writes_allowed(&self.command_history_path, &self.recovery_warnings)?;
        let parent = self
            .command_history_path
            .parent()
            .ok_or_else(|| AppError::new("config directory has no parent"))?;
        std::fs::create_dir_all(parent)?;

        // Compact JSON: unlike the other stores this file is rewritten on
        // every executed command, so keep the write as small as possible.
        let entries = serde_json::to_string(&*self.command_history.lock())?;
        self.writer.write(&self.command_history_path, entries)
    }
}

/// `appearance.json`: the little the window has to know before the webview
/// exists. Every other front-end setting lives in the webview's localStorage,
/// which nothing can read until the webview is up — and until the page paints,
/// the window shows the colour it was created with.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Appearance {
    #[serde(default)]
    theme: Theme,
    /// Disables costly WebKit/WebView2 and terminal effects on problematic
    /// graphics drivers. Read before the first webview exists; unlike the
    /// other frontend preferences this cannot wait for localStorage.
    #[serde(default)]
    compatibility_mode: bool,
    /// The main window's size when it last changed, so the next launch opens
    /// at it (`window_state`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    window: Option<WindowGeometry>,
}

/// The main window's size in logical pixels, so a display with another scale
/// factor gets the same apparent size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowGeometry {
    pub width: u32,
    pub height: u32,
    /// Whether the window was maximized; `width` and `height` are then the
    /// size it restores to.
    #[serde(default)]
    pub maximized: bool,
}

/// Serializes the read-modify-write of `appearance.json`: the theme arrives
/// from an IPC command, the window size from its own writer thread.
static APPEARANCE_LOCK: Mutex<()> = Mutex::new(());

/// The theme the front end last applied, dark until it has said otherwise.
/// The window is created in this theme's background colour, so a light-theme
/// user no longer watches a dark window while the webview starts (issue #35).
pub fn startup_theme() -> Theme {
    startup_theme_at(&appearance_path_for(&config_path()))
}

/// Remembers the theme for the next launch.
pub fn save_startup_theme(theme: Theme) -> Result<()> {
    save_startup_theme_at(&appearance_path_for(&config_path()), theme)
}

/// Whether the user opted into the software-friendly rendering path.
pub fn startup_compatibility_mode() -> bool {
    startup_compatibility_mode_at(&appearance_path_for(&config_path()))
}

/// Remembers the compatibility-mode switch for the next launch.
pub fn save_startup_compatibility_mode(enabled: bool) -> Result<()> {
    save_startup_compatibility_mode_at(&appearance_path_for(&config_path()), enabled)
}

/// The size the main window last had, if a launch has recorded one.
pub fn startup_window() -> Option<WindowGeometry> {
    startup_window_at(&appearance_path_for(&config_path()))
}

/// Remembers the main window's size for the next launch.
pub fn save_window_geometry(window: WindowGeometry) -> Result<()> {
    save_window_geometry_at(&appearance_path_for(&config_path()), window)
}

pub(crate) fn startup_theme_at(path: &Path) -> Theme {
    read_appearance(path).theme
}

pub(crate) fn save_startup_theme_at(path: &Path, theme: Theme) -> Result<()> {
    let _guard = APPEARANCE_LOCK.lock();
    let mut appearance = read_appearance(path);
    // The front end applies its theme on every start, not only when it
    // changes, so the usual call has nothing to write.
    if appearance.theme == theme {
        return Ok(());
    }
    appearance.theme = theme;
    write_appearance(path, &appearance)
}

pub(crate) fn startup_compatibility_mode_at(path: &Path) -> bool {
    read_appearance(path).compatibility_mode
}

pub(crate) fn save_startup_compatibility_mode_at(path: &Path, enabled: bool) -> Result<()> {
    let _guard = APPEARANCE_LOCK.lock();
    let mut appearance = read_appearance(path);
    if appearance.compatibility_mode == enabled {
        return Ok(());
    }
    appearance.compatibility_mode = enabled;
    write_appearance(path, &appearance)
}

pub(crate) fn startup_window_at(path: &Path) -> Option<WindowGeometry> {
    read_appearance(path)
        .window
        .filter(|window| window.width > 0 && window.height > 0)
}

pub(crate) fn save_window_geometry_at(path: &Path, window: WindowGeometry) -> Result<()> {
    let _guard = APPEARANCE_LOCK.lock();
    let mut appearance = read_appearance(path);
    // Every launch reports the size it was created at, which is this one.
    if appearance.window == Some(window) {
        return Ok(());
    }
    appearance.window = Some(window);
    write_appearance(path, &appearance)
}

/// A missing or damaged file means the defaults: dark, and no size to restore.
fn read_appearance(path: &Path) -> Appearance {
    read_json(path).unwrap_or_default()
}

fn write_appearance(path: &Path, appearance: &Appearance) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| AppError::new("config directory has no parent"))?;
    std::fs::create_dir_all(parent)?;
    write_owner_only(path, &serde_json::to_string_pretty(appearance)?)
}

/// Whether `path` carries the data-file extension (`.edgeterm`, any case).
pub fn is_data_file_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case(APP_DATA_EXTENSION))
}

/// Refuses files that are not EdgeTerm exports or come from a newer layout.
pub fn validate_app_data(data: &AppData) -> Result<()> {
    if data.app != APP_DATA_APP {
        return Err(AppError::new("not an EdgeTerm data file"));
    }
    if data.format == 0 {
        return Err(AppError::new("not an EdgeTerm data file: missing format"));
    }
    if data.format > APP_DATA_FORMAT {
        return Err(AppError::new(format!(
            "this data file was written by a newer EdgeTerm (format {} > {})",
            data.format, APP_DATA_FORMAT
        )));
    }
    Ok(())
}

/// "web (copy)", then "web (copy 2)", … — the first that `taken` refuses.
/// Copying a copy counts on from the original's name instead of stacking
/// another "(copy)".
fn copy_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = name
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" (copy"))
        .filter(|(_, n)| {
            n.is_empty()
                || n.strip_prefix(' ')
                    .is_some_and(|n| n.parse::<u32>().is_ok())
        })
        .map_or(name, |(base, _)| base);
    (1..)
        .map(|n| match n {
            1 => format!("{base} (copy)"),
            n => format!("{base} (copy {n})"),
        })
        .find(|candidate| !taken(candidate))
        .expect("an unbounded range always has a free name")
}

/// Strips the secrets a profile may carry; every profile that leaves the
/// store in an export, or enters it from an import, passes through here.
pub fn redact_profile(mut profile: SessionProfile) -> SessionProfile {
    profile.password = None;
    profile.passphrase = None;
    profile
}

/// The grouping namespace a session kind belongs to. FTP and SFTP are both
/// remote-file sessions that share one Session-panel section and therefore one
/// set of folders: a group can hold servers of either protocol. SSH and
/// Telnet likewise share the remote-shell section, so a site's folder holds
/// its devices whichever way they are reached. Group membership and nesting
/// are compared by category rather than exact kind.
/// Mirrors `groupCategory` in the frontend's `sessionGroups.ts`.
fn group_category(kind: SessionKind) -> SessionKind {
    match kind {
        SessionKind::Sftp => SessionKind::Ftp,
        SessionKind::Telnet => SessionKind::Ssh,
        other => other,
    }
}

fn same_group_category(a: SessionKind, b: SessionKind) -> bool {
    group_category(a) == group_category(b)
}

/// Drops parent links that point nowhere, to a group of another category, to
/// the group itself or around a cycle. Detaching one link never invalidates
/// another, so a single pass is enough.
fn detach_invalid_parents(groups: &mut [SessionGroup]) {
    for index in 0..groups.len() {
        let Some(parent_id) = groups[index].parent_id.clone() else {
            continue;
        };
        let group_id = groups[index].id.clone();
        let kind = groups[index].kind;
        let valid_parent = parent_id != group_id
            && groups
                .iter()
                .any(|group| group.id == parent_id && same_group_category(group.kind, kind));
        if !valid_parent || subtree_ids(groups, &group_id).contains(&parent_id) {
            groups[index].parent_id = None;
        }
    }
}

/// Ids of `root` and every group nested below it, in no particular order.
fn subtree_ids(groups: &[SessionGroup], root: &str) -> Vec<String> {
    let mut ids = vec![root.to_string()];
    let mut cursor = 0;
    while cursor < ids.len() {
        let parent = ids[cursor].clone();
        for group in groups {
            if group.parent_id.as_deref() == Some(parent.as_str()) && !ids.contains(&group.id) {
                ids.push(group.id.clone());
            }
        }
        cursor += 1;
    }
    ids
}

fn unix_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        // Milliseconds since 1970 overflow an i64 in the year 292 million;
        // saturating keeps the cast defined on the way there.
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Encrypts the secret map under `key` with a fresh random nonce.
fn seal_credentials(key: &VaultKey, plaintext: &[u8]) -> Result<EncryptedCredentials> {
    let mut nonce = [0u8; VAULT_NONCE_LEN];
    ring::rand::SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| AppError::new("random number generator unavailable"))?;
    let sealing = aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &key.key)
            .map_err(|_| AppError::new("invalid vault key"))?,
    );
    let mut in_out = plaintext.to_vec();
    sealing
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::empty(),
            &mut in_out,
        )
        .map_err(|_| AppError::new("failed to encrypt credentials"))?;
    Ok(EncryptedCredentials {
        encrypted: true,
        kdf: VAULT_KDF.to_string(),
        cipher: VAULT_CIPHER.to_string(),
        salt: B64.encode(&key.salt),
        nonce: B64.encode(nonce),
        ciphertext: B64.encode(&in_out),
    })
}

/// Derives this machine's key for `envelope` and decrypts the secret map. A
/// file from another machine or account fails the authentication tag.
fn open_credentials(
    envelope: &EncryptedCredentials,
) -> Result<(HashMap<String, StoredSecrets>, VaultKey)> {
    if envelope.kdf != VAULT_KDF || envelope.cipher != VAULT_CIPHER {
        return Err(AppError::new(
            "credentials.json was written by a newer EdgeTerm (unknown cipher)",
        ));
    }
    let decode = |field: &str, value: &str| {
        B64.decode(value)
            .map_err(|_| AppError::new(format!("credentials.json is corrupt: bad {field}")))
    };
    let salt = decode("salt", &envelope.salt)?;
    let nonce: [u8; VAULT_NONCE_LEN] = decode("nonce", &envelope.nonce)?
        .try_into()
        .map_err(|_| AppError::new("credentials.json is corrupt: bad nonce"))?;
    let mut in_out = decode("ciphertext", &envelope.ciphertext)?;
    let key = VaultKey::from_salt(salt);
    let opening = aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &key.key)
            .map_err(|_| AppError::new("invalid vault key"))?,
    );
    let plaintext = opening
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::empty(),
            &mut in_out,
        )
        .map_err(|_| {
            AppError::new("credentials.json cannot be opened on this machine or account")
        })?;
    let secrets = serde_json::from_slice(plaintext)
        .map_err(|_| AppError::new("credentials.json is corrupt"))?;
    Ok((secrets, key))
}

fn sync_secrets(profile: &SessionProfile, credentials: &mut HashMap<String, StoredSecrets>) {
    if !matches!(
        profile.kind,
        SessionKind::Ssh | SessionKind::Ftp | SessionKind::Sftp | SessionKind::Telnet
    ) || (matches!(profile.kind, SessionKind::Ssh | SessionKind::Sftp)
        && profile.auth == Some(AuthKind::Agent))
    {
        credentials.remove(&profile.id);
        return;
    }

    // FTP and Telnet hold a password and nothing else; Telnet's is typed at
    // the server's login prompt (see `telnet::AutoLogin`).
    if matches!(profile.kind, SessionKind::Ftp | SessionKind::Telnet) {
        let stored = credentials.entry(profile.id.clone()).or_default();
        stored.passphrase = None;
        if let Some(password) = &profile.password {
            stored.password = (!password.is_empty()).then(|| password.clone());
        }
        if stored.password.is_none() {
            credentials.remove(&profile.id);
        }
        return;
    }

    let stored = credentials.entry(profile.id.clone()).or_default();
    match profile.auth.unwrap_or_default() {
        AuthKind::Password => {
            stored.passphrase = None;
            if let Some(password) = &profile.password {
                stored.password = (!password.is_empty()).then(|| password.clone());
            }
        }
        AuthKind::PublicKey => {
            stored.password = None;
            if let Some(passphrase) = &profile.passphrase {
                stored.passphrase = (!passphrase.is_empty()).then(|| passphrase.clone());
            }
        }
        AuthKind::Agent => unreachable!(),
    }

    if stored.password.is_none() && stored.passphrase.is_none() {
        credentials.remove(&profile.id);
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
}

/// Reads a store file, preserving an unreadable original before returning the
/// default. A missing file is the normal first-launch case. On parse/I/O
/// failure the file is renamed to a sibling `.corrupt-<timestamp>` copy. If
/// that preservation fails, `quarantine_unreadable` records a warning and the
/// path is left untouched; writes must then refuse to replace it.
fn read_json_or_recover<T: serde::de::DeserializeOwned>(
    path: &Path,
    warnings: &mut Vec<String>,
) -> Option<T> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            let message = format!("{} could not be read ({error})", path.display());
            warnings.push(message);
            // A read failure can hide a valid or recoverable configuration.
            // Preserve the original before an empty default is ever persisted;
            // if it cannot be moved, quarantine_unreadable blocks writes.
            quarantine_unreadable(path, warnings);
            return None;
        }
    };
    match serde_json::from_str(&raw) {
        Ok(value) => Some(value),
        Err(error) => {
            let message = format!("{} is invalid JSON ({error})", path.display());
            warnings.push(message);
            quarantine_unreadable(path, warnings);
            None
        }
    }
}

fn quarantine_unreadable(path: &Path, warnings: &mut Vec<String>) {
    if std::fs::symlink_metadata(path).is_err() {
        return;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let backup = path.with_file_name(format!(
        ".{}.corrupt-{stamp}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("store")
    ));
    match std::fs::rename(path, &backup) {
        Ok(()) => {
            let message = format!(
                "{} was preserved as {} before starting with defaults; review or restore that copy",
                path.display(),
                backup.display()
            );
            warnings.push(message.clone());
            crate::log_error!("EdgeTerm: {message}");
        }
        Err(error) => {
            let message = format!(
                "{} could not be preserved ({error}); automatic writes are blocked until it is repaired or moved aside",
                path.display()
            );
            warnings.push(message.clone());
            crate::log_error!("EdgeTerm: {message}");
        }
    }
}

/// Secrets are scoped to the endpoint and the authentication mechanism.
/// Imported profiles may reuse an ID, but that must not reuse a password for
/// a different host, user, protocol or key.
fn secrets_can_move_between(old: &SessionProfile, new: &SessionProfile) -> bool {
    fn endpoint(p: &SessionProfile) -> (String, Option<u16>, &str, &str) {
        (
            p.host.as_deref().unwrap_or("").to_ascii_lowercase(),
            p.port,
            p.username.as_deref().unwrap_or(""),
            p.jump_profile_id.as_deref().unwrap_or(""),
        )
    }
    let same_secret_protocol = matches!(
        (old.kind, new.kind),
        (
            SessionKind::Ssh | SessionKind::Sftp,
            SessionKind::Ssh | SessionKind::Sftp
        ) | (SessionKind::Ftp, SessionKind::Ftp)
            | (SessionKind::Telnet, SessionKind::Telnet)
    );
    same_secret_protocol
        && endpoint(old) == endpoint(new)
        && old.auth == new.auth
        && old.private_key_path == new.private_key_path
}

/// Called by persist paths: if an unreadable file could not be moved aside,
/// refusing the write is the last protection against replacing the only copy.
fn ensure_recovery_writes_allowed(path: &Path, warnings: &Mutex<Vec<String>>) -> Result<()> {
    let blocked = warnings.lock().iter().any(|w| {
        w.contains(&format!("{} could not be preserved", path.display()))
            && w.contains("automatic writes are blocked")
    });
    if !blocked {
        return Ok(());
    }
    // Only a confirmed absence means the user moved the damaged file aside.
    // `Path::exists` also returns false on metadata permission/I/O errors,
    // which must not silently lift the protection.
    if matches!(
        std::fs::symlink_metadata(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    ) {
        return Ok(());
    }
    Err(AppError::new(format!(
        "{} needs manual recovery before EdgeTerm can save; move or repair the unreadable file first",
        path.display()
    )))
}

fn credentials_path_for(path: &Path) -> PathBuf {
    path.with_file_name("credentials.json")
}

fn groups_path_for(path: &Path) -> PathBuf {
    path.with_file_name("session_groups.json")
}

fn sender_commands_path_for(path: &Path) -> PathBuf {
    path.with_file_name("sender_commands.json")
}

fn command_history_path_for(path: &Path) -> PathBuf {
    path.with_file_name("command_history.json")
}

fn appearance_path_for(path: &Path) -> PathBuf {
    path.with_file_name("appearance.json")
}

/// A `data` directory next to the executable switches the application into
/// portable mode (the VS Code convention): every configuration file lives in
/// that directory, so the whole application travels as one folder.  The
/// Windows portable zip ships the directory; installers never create one, so
/// installed copies keep using the OS configuration directory.
pub fn portable_data_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    portable_data_dir_in(exe.parent()?)
}

pub(crate) fn portable_data_dir_in(exe_dir: &Path) -> Option<PathBuf> {
    let dir = exe_dir.join("data");
    dir.is_dir().then_some(dir)
}

/// The directory this installation keeps its files in: the portable `data`
/// directory when present, the OS configuration directory otherwise.
pub fn config_dir() -> PathBuf {
    match portable_data_dir() {
        Some(dir) => dir,
        None => dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("EdgeTerm"),
    }
}

fn config_path() -> PathBuf {
    config_dir().join("sessions.json")
}

/// One store file write handed to the `Writer` thread.
enum WriteJob {
    Write {
        path: PathBuf,
        contents: String,
    },
    /// Barrier used on quit so pending writes land before the process exits.
    Flush(Sender<()>),
}

/// The single thread every store file is written on. Each write ends with a
/// flush (`write_owner_only`), and a store file is rewritten whole: doing that
/// inline would hold the caller's thread — often the UI event loop's — for as
/// long as the disk takes. Queueing the writes also keeps the files in the
/// order they were saved, and lets the caller return as soon as the snapshot
/// is queued.
struct Writer {
    jobs: Option<Sender<WriteJob>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Writer {
    fn new() -> Self {
        let (jobs, queue) = mpsc::channel::<WriteJob>();
        // If the thread cannot be started the queue is dropped with it, and
        // `write` falls back to writing on the calling thread.
        let thread = std::thread::Builder::new()
            .name("edgeterm-store".into())
            .spawn(move || {
                while let Ok(job) = queue.recv() {
                    match job {
                        WriteJob::Write { path, contents } => {
                            if let Err(error) = write_owner_only(&path, &contents) {
                                crate::log_error!(
                                    "EdgeTerm: could not write {}: {error}",
                                    path.display()
                                );
                            }
                        }
                        WriteJob::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            })
            .ok();
        Self {
            jobs: Some(jobs),
            thread,
        }
    }

    /// Queues `contents` for `path`. Serialization stays with the caller: it
    /// is cheap, and the snapshot has to be taken under the store's locks
    /// anyway.
    fn write(&self, path: &Path, contents: String) -> Result<()> {
        let Some(jobs) = &self.jobs else {
            return write_owner_only(path, &contents);
        };
        match jobs.send(WriteJob::Write {
            path: path.to_path_buf(),
            contents,
        }) {
            Ok(()) => Ok(()),
            // No writer thread to hand it to: write here rather than lose it.
            Err(mpsc::SendError(WriteJob::Write { path, contents })) => {
                write_owner_only(&path, &contents)
            }
            Err(mpsc::SendError(WriteJob::Flush(_))) => {
                Err(AppError::new("the store writer stopped"))
            }
        }
    }

    fn flush(&self) {
        let Some(jobs) = &self.jobs else {
            return;
        };
        let (done, wait) = mpsc::channel();
        if jobs.send(WriteJob::Flush(done)).is_ok() && wait.recv().is_err() {
            crate::log_error!("EdgeTerm: store writer stopped before the flush completed");
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // Close the queue first so the writer drains what is left and exits,
        // then wait for it: a save made just before shutdown must reach disk.
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Writes `contents` to `path` through a staging file that is then renamed
/// over it. Every store file is rewritten whole, so a crash between the write
/// and the flush would otherwise leave a truncated `sessions.json` — and all
/// the saved sessions with it. The staging file is created owner-only, and the
/// rename carries that mode to the target.
pub fn write_owner_only(path: &Path, contents: &str) -> Result<()> {
    let staging = staging_path(path);
    if let Err(error) = write_staged(&staging, contents) {
        let _ = std::fs::remove_file(&staging);
        return Err(error);
    }
    // Same directory, so this stays within one file system and is atomic on
    // every platform we ship: on Windows `rename` replaces the target too.
    if let Err(error) = std::fs::rename(&staging, path) {
        let _ = std::fs::remove_file(&staging);
        return Err(error.into());
    }
    Ok(())
}

/// The staging name a write goes through. Unique per call, so two writers of
/// one path (the session store and the window geometry, say) never share a
/// file, and recognisable in a directory listing after a crash left one.
///
/// Built from the process and the serial alone rather than from the target's
/// name: a file already close to the platform's name limit would otherwise
/// fail to write at all, and the directory is the part that matters.
fn staging_path(path: &Path) -> PathBuf {
    static WRITES: AtomicU64 = AtomicU64::new(0);

    let serial = WRITES.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!(".edgeterm-{}-{serial}.tmp", std::process::id()))
}

fn write_staged(staging: &Path, contents: &str) -> Result<()> {
    use std::io::Write;

    let mut options = std::fs::OpenOptions::new();
    // `create_new` refuses an existing file, so a leftover staging file — or
    // one another user planted in a shared temporary directory — is never
    // written through.
    options.write(true).create_new(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options.open(staging)?;
    file.write_all(contents.as_bytes())?;
    // Flushed before the rename, so the target never names a file whose
    // contents are still only in the page cache.
    file.sync_all()?;
    Ok(())
}
