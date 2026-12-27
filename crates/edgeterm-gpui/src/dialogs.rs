//! Session / authentication / confirmation dialogs and dialog key routing.

use gpui::{Context, KeyDownEvent, Window};

use edgeterm_core::model::{
    AuthKind, AuthPrompt, CommandScope, LineEnding, SessionGroup, SessionKind, SessionProfile,
};

use crate::state::{
    COMMON_BAUD_RATES, Dialog, EdgeTermApp, EditableText, FocusKind, FormState, SessionDialogState,
    color_for_session, default_port, default_profile, flattened_group_choices, group_category,
    port_after_kind_switch, random_session_color,
};
use crate::theme::ThemeMode;

/// Localizes one of the structured warnings returned by `import_ssh_config`.
fn localize_ssh_warning(language: &str, raw: &str) -> String {
    if let Some((alias, rest)) = raw.split_once(": ") {
        if let Some(hops) = rest
            .strip_prefix("its ProxyJump has ")
            .and_then(|value| value.split(" hops;").next())
        {
            return crate::i18n::translate(
                language,
                "{alias}: its ProxyJump has {hops} hops; multi-hop jumps are not imported, so set a jump host by hand if you need one",
                &[("alias", alias), ("hops", hops)],
            );
        }
        if let Some((hop, error)) = rest
            .strip_prefix("jump host ")
            .and_then(|value| value.split_once(": "))
        {
            let error = crate::i18n::localize_diagnostic_text(language, error);
            return crate::i18n::translate(
                language,
                "{alias}: jump host {hop}: {error}",
                &[("alias", alias), ("hop", hop), ("error", error.as_str())],
            );
        }
        let error = crate::i18n::localize_diagnostic_text(language, rest);
        return crate::i18n::translate(
            language,
            "{alias}: {error}",
            &[("alias", alias), ("error", error.as_str())],
        );
    }
    raw.to_string()
}

/// The default name used when the dialog's Name field is left empty.
pub fn session_default_name(form: &FormState, kind: SessionKind) -> String {
    match kind {
        SessionKind::Local => "shell".into(),
        SessionKind::Serial => {
            let port = form.get("port_name").trim();
            if port.is_empty() {
                "serial".into()
            } else {
                port.to_string()
            }
        }
        SessionKind::Ssh | SessionKind::Sftp | SessionKind::Ftp | SessionKind::Telnet => {
            let host = form.get("host").trim();
            if host.is_empty() {
                match kind {
                    SessionKind::Ssh => "ssh",
                    SessionKind::Sftp => "sftp",
                    SessionKind::Ftp => "ftp",
                    SessionKind::Telnet => "telnet",
                    _ => "session",
                }
                .into()
            } else {
                host.to_string()
            }
        }
    }
}

/// Normalizes the dialog form into a savable profile, mirroring
/// `normalized()` and `validateProfile()` in `SessionDialog.tsx`.
pub fn build_session_profile(
    form: &FormState,
    state: &SessionDialogState,
) -> Result<SessionProfile, String> {
    let kind = state.kind;
    let is_file = matches!(kind, SessionKind::Ftp | SessionKind::Sftp);
    let mut profile = default_profile(kind, state.group_id.clone());
    if let Some(id) = &state.editing_id {
        profile.id = id.clone();
    }

    let mut name = form.get("name").trim().to_string();
    if name.is_empty() {
        name = session_default_name(form, state.kind);
    }
    profile.name = name;
    profile.group_id = state.group_id.clone();
    let color = form.get("color").trim();
    profile.color = if color.is_empty() {
        None
    } else {
        Some(color.to_string())
    };

    // Encoding belongs to terminal sessions and UTF-8 is stored as absent.
    let encoding = form.get("encoding").trim().to_ascii_lowercase();
    profile.encoding = if !is_file && !encoding.is_empty() && encoding != "utf-8" {
        Some(encoding)
    } else {
        None
    };

    // Locale is only meaningful to local shells and SSH servers.
    let locale = form.get("locale").trim();
    let locale = if matches!(kind, SessionKind::Local | SessionKind::Ssh) && !locale.is_empty() {
        Some(locale.to_string())
    } else {
        None
    };
    if let Some(locale) = &locale {
        let valid = !locale.is_empty()
            && locale.len() <= 64
            && locale
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '@' | '-'));
        if !valid {
            return Err("Locale must be a locale name such as en_US.UTF-8 or C.UTF-8.".into());
        }
    }
    profile.locale = locale;

    // ^? is xterm's own and stored as absent.
    let backspace = form.get("backspace").trim();
    profile.backspace = if !is_file && backspace == "controlH" {
        Some("controlH".into())
    } else {
        None
    };

    // Recording is terminal-only; the folder stays even while the box is off.
    profile.record = !is_file && form.bool("record");
    let record_dir = form.get("record_dir").trim();
    profile.record_dir = if is_file || record_dir.is_empty() {
        None
    } else {
        Some(record_dir.to_string())
    };
    profile.confirm_close = Some(form.bool("confirm_close"));

    match kind {
        SessionKind::Local => {
            let shell = form.get("shell").trim();
            profile.shell = if shell.is_empty() {
                None
            } else {
                Some(shell.to_string())
            };
            let cwd = form.get("cwd").trim();
            profile.cwd = if cwd.is_empty() {
                None
            } else {
                Some(cwd.to_string())
            };
            profile.legacy_compat = false;
            profile.auto_sftp = None;
        }
        SessionKind::Serial => {
            // A serial profile may be saved before a device is chosen; the
            // connect step reports the missing port. The baud rate is the
            // one field the dialog validates (matching the React form).
            let port_name = form.get("port_name").trim();
            profile.port_name = if port_name.is_empty() {
                None
            } else {
                Some(port_name.to_string())
            };
            let baud_text = form.get("baud_rate").trim();
            let baud: u32 = match baud_text.parse::<u32>() {
                Ok(baud) if baud > 0 => baud,
                _ => {
                    return Err(
                        "Baud rate must be a positive whole number up to 4294967295.".into(),
                    );
                }
            };
            profile.baud_rate = Some(baud);
            let data_bits: u8 = form
                .get("data_bits")
                .trim()
                .parse()
                .ok()
                .filter(|bits| (5..=8).contains(bits))
                .unwrap_or(8);
            profile.data_bits = Some(data_bits);
            let stop_bits: u8 = form
                .get("stop_bits")
                .trim()
                .parse()
                .ok()
                .filter(|bits| matches!(bits, 1 | 2))
                .unwrap_or(1);
            profile.stop_bits = Some(stop_bits);
            let parity = form.get("parity").trim();
            profile.parity = Some(
                if matches!(parity, "odd" | "even") {
                    parity
                } else {
                    "none"
                }
                .to_string(),
            );
            let flow = form.get("flow_control").trim();
            profile.flow_control = Some(
                if matches!(flow, "software" | "hardware") {
                    flow
                } else {
                    "none"
                }
                .to_string(),
            );
            profile.legacy_compat = false;
            profile.auto_sftp = None;
        }
        SessionKind::Ssh | SessionKind::Sftp | SessionKind::Ftp | SessionKind::Telnet => {
            // Like the React dialog, a profile can be saved before a host
            // is filled in; an invalid jump host is dropped by the store.
            let host = form.get("host").to_string();
            profile.host = if host.is_empty() { None } else { Some(host) };
            let port_text = form.get("port").trim();
            let fallback_port = match kind {
                SessionKind::Ftp => 21,
                SessionKind::Telnet => 23,
                _ => 22,
            };
            let port: u16 = if port_text.is_empty() {
                fallback_port
            } else {
                let parsed: u16 = port_text
                    .parse()
                    .map_err(|_| "Port must be a number between 1 and 65535".to_string())?;
                if parsed == 0 { fallback_port } else { parsed }
            };
            profile.port = Some(port);
            let username = if kind == SessionKind::Telnet {
                form.get("username").trim().to_string()
            } else {
                form.get("username").to_string()
            };
            profile.username = if username.is_empty() {
                None
            } else {
                Some(username)
            };

            if matches!(kind, SessionKind::Ssh | SessionKind::Sftp) {
                let auth = match form.get("auth") {
                    "key" => AuthKind::PublicKey,
                    "agent" => AuthKind::Agent,
                    _ => AuthKind::Password,
                };
                profile.auth = Some(auth);
                let password = form.get("password").to_string();
                profile.password = if password.is_empty() {
                    None
                } else {
                    Some(password)
                };
                let key = form.get("private_key_path").to_string();
                profile.private_key_path = if key.is_empty() { None } else { Some(key) };
                let passphrase = form.get("passphrase").to_string();
                profile.passphrase = if passphrase.is_empty() {
                    None
                } else {
                    Some(passphrase)
                };
                let jump = form.get("jump_profile_id").trim();
                profile.jump_profile_id = if jump.is_empty() {
                    None
                } else {
                    Some(jump.to_string())
                };
                profile.legacy_compat = form.bool("legacy_compat");
                profile.auto_sftp = if kind == SessionKind::Ssh {
                    Some(form.bool("auto_sftp"))
                } else {
                    None
                };
            } else {
                // FTP and Telnet save the optional password typed here;
                // SSH-only authentication and transport options stay off.
                profile.auth = None;
                let password = form.get("password").to_string();
                profile.password = if password.is_empty() {
                    None
                } else {
                    Some(password)
                };
                profile.private_key_path = None;
                profile.passphrase = None;
                profile.jump_profile_id = None;
                profile.legacy_compat = false;
                profile.auto_sftp = None;
            }
        }
    }
    Ok(profile)
}

/// Jump-host choices for the dialog: saved SSH transports that neither point
/// at the profile being edited nor loop back through it, labelled the same
/// way as the React dialog.
pub fn jump_host_choices(
    profiles: &[SessionProfile],
    editing_id: Option<&str>,
) -> Vec<(String, String)> {
    let leads_back = |candidate: &SessionProfile| -> bool {
        let Some(editing_id) = editing_id else {
            return false;
        };
        let mut seen = std::collections::HashSet::new();
        let mut current = Some(candidate);
        while let Some(profile) = current {
            if profile.id == editing_id {
                return true;
            }
            if !seen.insert(profile.id.clone()) {
                return false;
            }
            current = profile
                .jump_profile_id
                .as_deref()
                .and_then(|id| profiles.iter().find(|p| p.id == id));
        }
        false
    };
    profiles
        .iter()
        .filter(|p| {
            !p.id.is_empty()
                && p.is_ssh_transport()
                && editing_id != Some(p.id.as_str())
                && !leads_back(p)
        })
        .map(|p| {
            let label = format!(
                "{} — {}@{}:{}",
                p.name,
                p.username.as_deref().unwrap_or(""),
                p.host.as_deref().unwrap_or(""),
                p.port.unwrap_or(22)
            );
            (p.id.clone(), label)
        })
        .collect()
}

impl EdgeTermApp {
    // --- opening dialogs ----------------------------------------------------

    pub fn open_session_dialog(
        &mut self,
        editing: Option<&str>,
        kind: SessionKind,
        group_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let existing = editing.and_then(|id| self.profiles.iter().find(|p| p.id == id).cloned());
        let mut kind = existing.as_ref().map(|p| p.kind).unwrap_or(kind);
        // A file-session group is stored under the canonical "ftp" kind, but
        // creating a session in it starts with the encrypted SFTP choice.
        if existing.is_none() && kind == SessionKind::Ftp {
            let in_file_group = group_id
                .as_deref()
                .and_then(|id| self.groups.iter().find(|g| g.id == id))
                .map(|g| group_category(g.kind) == SessionKind::Ftp)
                .unwrap_or(false);
            if in_file_group {
                kind = SessionKind::Sftp;
            }
        }
        let profile = match existing.clone() {
            Some(mut profile) => {
                if profile.color.is_none() {
                    let seed = if profile.id.is_empty() {
                        profile.name.as_str()
                    } else {
                        profile.id.as_str()
                    };
                    profile.color = Some(color_for_session(seed).to_string());
                }
                if matches!(profile.kind, SessionKind::Ftp | SessionKind::Sftp) {
                    profile.record = false;
                }
                profile
            }
            None => {
                let mut profile = default_profile(kind, group_id.clone());
                profile.color = Some(random_session_color().to_string());
                profile.confirm_close = Some(self.settings.confirm_close);
                if !matches!(kind, SessionKind::Ftp | SessionKind::Sftp) {
                    profile.record = self.settings.default_record;
                }
                profile
            }
        };
        self.populate_session_form(&profile, kind);
        self.form.active = Some("name".into());
        self.dialog = Some(Dialog::Session(SessionDialogState {
            editing_id: existing.map(|p| p.id),
            save_tab_id: None,
            kind,
            group_id: profile.group_id.clone(),
            color: profile.color.clone(),
            show_secrets: false,
            error: None,
            connecting_tab_id: None,
        }));
        self.focus_kind = FocusKind::Dialog;
        self.session_dialog_scroll
            .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
        cx.notify();
        // A device plugged in since launch should show up without a restart.
        if kind == SessionKind::Serial {
            self.session_dialog_refresh_serial_ports(cx);
        }
    }

    fn populate_session_form(&mut self, profile: &SessionProfile, kind: SessionKind) {
        self.form.clear();
        self.form.set("name", profile.name.clone());
        self.form
            .set("group", profile.group_id.clone().unwrap_or_default());
        self.form
            .set("color", profile.color.clone().unwrap_or_default());
        self.form
            .set("encoding", profile.encoding.clone().unwrap_or_default());
        self.form
            .set("locale", profile.locale.clone().unwrap_or_default());
        self.form.set(
            "backspace",
            profile
                .backspace
                .clone()
                .unwrap_or_else(|| self.settings.default_backspace.clone()),
        );
        self.form.set_bool("record", profile.record);
        self.form
            .set("record_dir", profile.record_dir.clone().unwrap_or_default());
        self.form.set_bool(
            "confirm_close",
            profile.confirm_close.unwrap_or(self.settings.confirm_close),
        );
        self.form
            .set("shell", profile.shell.clone().unwrap_or_default());
        self.form
            .set("cwd", profile.cwd.clone().unwrap_or_default());
        self.form
            .set("host", profile.host.clone().unwrap_or_default());
        self.form.set(
            "port",
            profile
                .port
                .map(|p| p.to_string())
                .unwrap_or_else(|| default_port(kind).to_string()),
        );
        self.form
            .set("username", profile.username.clone().unwrap_or_default());
        let auth = match profile.auth.unwrap_or(AuthKind::Password) {
            AuthKind::Password => "password",
            AuthKind::PublicKey => "key",
            AuthKind::Agent => "agent",
        };
        self.form.set("auth", auth);
        self.form
            .set("password", profile.password.clone().unwrap_or_default());
        self.form.set(
            "private_key_path",
            profile.private_key_path.clone().unwrap_or_default(),
        );
        self.form
            .set("passphrase", profile.passphrase.clone().unwrap_or_default());
        self.form.set(
            "jump_profile_id",
            profile.jump_profile_id.clone().unwrap_or_default(),
        );
        self.form.set_bool("auto_sftp", profile.auto_sftp_enabled());
        self.form.set_bool("legacy_compat", profile.legacy_compat);
        self.form
            .set("port_name", profile.port_name.clone().unwrap_or_default());
        self.form.set(
            "baud_rate",
            profile
                .baud_rate
                .map(|b| b.to_string())
                .unwrap_or_else(|| "115200".into()),
        );
        self.form.set(
            "data_bits",
            profile
                .data_bits
                .map(|b| b.to_string())
                .unwrap_or_else(|| "8".into()),
        );
        self.form.set(
            "stop_bits",
            profile
                .stop_bits
                .map(|b| b.to_string())
                .unwrap_or_else(|| "1".into()),
        );
        self.form.set(
            "parity",
            profile.parity.clone().unwrap_or_else(|| "none".into()),
        );
        self.form.set(
            "flow_control",
            profile
                .flow_control
                .clone()
                .unwrap_or_else(|| "none".into()),
        );
    }

    /// Opens the session editor for a tab's "Save Session…" command. Saving
    /// updates the tab's live profile without reconnecting it.
    pub fn open_save_tab_dialog(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get(tab_id) else {
            return;
        };
        let mut profile = session.profile.clone();
        if profile.color.is_none() {
            let seed = if profile.id.is_empty() {
                profile.name.clone()
            } else {
                profile.id.clone()
            };
            profile.color = Some(color_for_session(&seed).to_string());
        }
        if matches!(profile.kind, SessionKind::Ftp | SessionKind::Sftp) {
            profile.record = false;
        }
        let kind = profile.kind;
        self.populate_session_form(&profile, kind);
        self.form.active = Some("name".into());
        self.dialog = Some(Dialog::Session(SessionDialogState {
            editing_id: (!profile.id.is_empty()).then(|| profile.id.clone()),
            save_tab_id: Some(tab_id.to_string()),
            kind,
            group_id: profile.group_id.clone(),
            color: profile.color.clone(),
            show_secrets: false,
            error: None,
            connecting_tab_id: None,
        }));
        self.focus_kind = FocusKind::Dialog;
        cx.notify();
    }

    pub fn open_auth_dialog(&mut self, prompt: AuthPrompt, cx: &mut Context<Self>) {
        self.form.clear();
        for (i, field) in prompt.prompts.iter().enumerate() {
            let key = format!("auth-{i}");
            self.form.set(&key, String::new());
            let _ = field;
        }
        self.form.active = Some("auth-0".into());
        self.dialog = Some(Dialog::Auth { prompt });
        self.focus_kind = FocusKind::Dialog;
        cx.notify();
    }

    pub fn open_settings_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::Settings);
        self.focus_kind = FocusKind::Dialog;
        cx.notify();
    }

    pub fn open_shortcuts_dialog(&mut self, cx: &mut Context<Self>) {
        self.shortcuts_draft = Some(self.settings.shortcuts.clone());
        self.dialog = Some(Dialog::Shortcuts {
            recording: None,
            message: None,
        });
        self.focus_kind = FocusKind::Dialog;
        cx.notify();
    }

    pub fn open_message(
        &mut self,
        title: impl Into<String>,
        body: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.dialog = Some(Dialog::Message {
            title: title.into(),
            body: body.into(),
        });
        self.focus_kind = FocusKind::Dialog;
        cx.notify();
    }

    // --- session dialog editing ---------------------------------------------

    pub fn session_dialog_kind(&self) -> Option<SessionKind> {
        match &self.dialog {
            Some(Dialog::Session(state)) => Some(state.kind),
            _ => None,
        }
    }

    /// Selects one of the four protocol cards. Clicking the already active
    /// card keeps its sub-protocol (SSH vs Telnet, SFTP vs FTP).
    pub fn session_dialog_select_protocol(&mut self, target: SessionKind, cx: &mut Context<Self>) {
        if let Some(current) = self.session_dialog_kind()
            && group_category(current) == group_category(target)
        {
            return;
        }
        self.session_dialog_set_kind(target, cx);
    }

    pub fn session_dialog_set_kind(&mut self, kind: SessionKind, cx: &mut Context<Self>) {
        let Some(Dialog::Session(state)) = self.dialog.as_mut() else {
            return;
        };
        if state.kind == kind {
            return;
        }
        let old_kind = state.kind;
        let same_category = group_category(old_kind) == group_category(kind);
        let new_port = port_after_kind_switch(old_kind, kind, self.form.get("port").trim());
        state.kind = kind;
        if !same_category {
            state.group_id = None;
            self.form.set("group", "");
        }
        self.form.set("port", new_port);
        self.session_dialog_scroll
            .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
        cx.notify();
    }

    pub fn session_dialog_set_auth(&mut self, auth: &str, cx: &mut Context<Self>) {
        self.form.set("auth", auth);
        cx.notify();
    }

    pub fn session_dialog_cycle_auth(&mut self, cx: &mut Context<Self>) {
        let next = match self.form.get("auth") {
            "password" => "key",
            "key" => "agent",
            _ => "password",
        };
        self.form.set("auth", next);
        cx.notify();
    }

    pub fn session_dialog_cycle_group(&mut self, cx: &mut Context<Self>) {
        let Some(kind) = self.session_dialog_kind() else {
            return;
        };
        let mut ids: Vec<Option<String>> = vec![None];
        for (id, _) in flattened_group_choices(&self.groups, kind) {
            ids.push(Some(id));
        }
        let current = self.form.get("group").to_string();
        let idx = ids
            .iter()
            .position(|id| id.as_deref().unwrap_or("") == current)
            .unwrap_or(0);
        let next = ids[(idx + 1) % ids.len()].clone();
        if let Some(Dialog::Session(state)) = self.dialog.as_mut() {
            state.group_id = next.clone();
        }
        self.form.set("group", next.unwrap_or_default());
        cx.notify();
    }

    pub fn session_dialog_group_label(&self) -> String {
        let kind = self.session_dialog_kind().unwrap_or(SessionKind::Ssh);
        let section = match group_category(kind) {
            SessionKind::Ssh => "SSH / Telnet Sessions",
            SessionKind::Ftp => "(S)FTP Sessions",
            SessionKind::Local => "Shell Sessions",
            SessionKind::Serial => "Serial Sessions",
            _ => "Sessions",
        };
        let id = self.form.get("group");
        let fallback = || format!("{} ({})", self.tr(section), self.tr("no group"));
        if id.is_empty() {
            return fallback();
        }
        flattened_group_choices(&self.groups, kind)
            .into_iter()
            .find(|(gid, _)| gid == id)
            .map(|(_, path)| path)
            .unwrap_or_else(fallback)
    }

    pub fn session_dialog_jump_choices(&self) -> Vec<(String, String)> {
        let editing_id = match &self.dialog {
            Some(Dialog::Session(state)) => state.editing_id.as_deref(),
            _ => None,
        };
        jump_host_choices(&self.profiles, editing_id)
    }

    pub fn session_dialog_jump_missing(&self) -> bool {
        let current = self.form.get("jump_profile_id");
        !current.is_empty()
            && !self
                .session_dialog_jump_choices()
                .iter()
                .any(|(id, _)| id == current)
    }

    pub fn session_dialog_jump_label(&self) -> String {
        let current = self.form.get("jump_profile_id");
        if current.is_empty() {
            return "None — connect directly".into();
        }
        if self.session_dialog_jump_missing() {
            return "(deleted session)".into();
        }
        self.session_dialog_jump_choices()
            .into_iter()
            .find(|(id, _)| id == current)
            .map(|(_, label)| label)
            .unwrap_or_else(|| "(deleted session)".into())
    }

    pub fn session_dialog_cycle_jump(&mut self, cx: &mut Context<Self>) {
        let choices = self.session_dialog_jump_choices();
        let current = self.form.get("jump_profile_id").to_string();
        let missing = self.session_dialog_jump_missing();
        let mut ids: Vec<Option<String>> = vec![None];
        if missing {
            ids.push(Some(current.clone()));
        }
        for (id, _) in choices {
            ids.push(Some(id));
        }
        let idx = ids
            .iter()
            .position(|id| id.as_deref().unwrap_or("") == current)
            .unwrap_or(0);
        let next = ids[(idx + 1) % ids.len()].clone();
        self.form.set("jump_profile_id", next.unwrap_or_default());
        cx.notify();
    }

    pub fn session_dialog_cycle_encoding(&mut self, forward: bool, cx: &mut Context<Self>) {
        let mut labels: Vec<String> = vec![String::new()];
        labels.extend(crate::state::ENCODINGS.iter().map(|s| s.to_string()));
        let current = self.form.get("encoding").to_string();
        let idx = labels.iter().position(|l| l == &current).unwrap_or(0);
        let next = if forward {
            (idx + 1) % labels.len()
        } else {
            (idx + labels.len() - 1) % labels.len()
        };
        self.form.set("encoding", labels[next].clone());
        cx.notify();
    }

    pub fn session_dialog_cycle_select(&mut self, key: &str, cx: &mut Context<Self>) {
        let options: Vec<String> = match key {
            "data_bits" => ["5", "6", "7", "8"].iter().map(|s| s.to_string()).collect(),
            "stop_bits" => ["1", "2"].iter().map(|s| s.to_string()).collect(),
            "parity" => ["none", "odd", "even"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            "flow_control" => ["none", "software", "hardware"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            "baud_rate" => COMMON_BAUD_RATES.iter().map(|s| s.to_string()).collect(),
            "port_name" => {
                if self.serial_ports.is_empty() {
                    self.toast("No serial ports were found");
                    cx.notify();
                    return;
                }
                self.serial_ports
                    .iter()
                    .map(|p| p.port_name.clone())
                    .collect()
            }
            _ => return,
        };
        let current = self.form.get(key).to_string();
        let next = options
            .iter()
            .position(|value| value == &current)
            .map(|idx| (idx + 1) % options.len())
            .unwrap_or(0);
        self.form.set(key, options[next].clone());
        cx.notify();
    }

    pub fn session_dialog_refresh_serial_ports(&mut self, cx: &mut Context<Self>) {
        match self.service.list_serial_ports() {
            Ok(ports) => {
                self.serial_ports = ports;
            }
            Err(error) => {
                self.serial_ports.clear();
                self.toast(self.tr_args(
                    "Could not list serial ports: {error}",
                    &[("error", &error.to_string())],
                ));
            }
        }
        cx.notify();
    }

    pub fn session_dialog_browse_record_dir(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(self.tr("Recording folder").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next()
                            && matches!(app.dialog, Some(Dialog::Session(_)))
                        {
                            app.form
                                .set("record_dir", path.to_string_lossy().into_owned());
                        }
                    }
                    Ok(Err(error)) => {
                        let message = app.tr_args(
                            "Could not open folder picker: {error}",
                            &[("error", &error.to_string())],
                        );
                        if let Some(Dialog::Session(state)) = app.dialog.as_mut() {
                            state.error = Some(message);
                        }
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn session_dialog_set_color(&mut self, color: Option<String>, cx: &mut Context<Self>) {
        if let Some(Dialog::Session(state)) = self.dialog.as_mut() {
            state.color = color.clone();
        }
        self.form.set("color", color.unwrap_or_default());
        cx.notify();
    }

    pub fn session_dialog_toggle_secrets(&mut self, cx: &mut Context<Self>) {
        if let Some(Dialog::Session(state)) = self.dialog.as_mut() {
            state.show_secrets = !state.show_secrets;
        }
        cx.notify();
    }

    pub fn session_dialog_toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        self.form.toggle(key);
        match key {
            "confirm_close" => {
                self.settings.confirm_close = self.form.bool("confirm_close");
                let _ = self.settings.save();
            }
            "record" => {
                self.settings.default_record = self.form.bool("record");
                let _ = self.settings.save();
            }
            "legacy_compat"
                if self.form.bool("legacy_compat")
                    && self.session_dialog_kind() == Some(SessionKind::Ssh) =>
            {
                self.form.set_bool("auto_sftp", false);
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn session_dialog_default_name(&self) -> String {
        let kind = self.session_dialog_kind().unwrap_or(SessionKind::Ssh);
        session_default_name(&self.form, kind)
    }

    pub fn session_dialog_summary(&self) -> String {
        let kind = self.session_dialog_kind().unwrap_or(SessionKind::Ssh);
        let name = self.tr(match kind {
            SessionKind::Local => "Shell",
            SessionKind::Ssh => "SSH",
            SessionKind::Telnet => "Telnet",
            SessionKind::Sftp => "SFTP",
            SessionKind::Ftp => "FTP",
            SessionKind::Serial => "Serial",
        });
        match kind {
            SessionKind::Local => {
                let shell = self.form.get("shell").trim();
                let shell = if shell.is_empty() {
                    if cfg!(target_os = "windows") {
                        "%COMSPEC%"
                    } else {
                        "$SHELL"
                    }
                } else {
                    shell
                };
                self.tr_args(
                    "{protocol} · {shell}",
                    &[("protocol", name), ("shell", shell)],
                )
            }
            SessionKind::Serial => {
                let port = self.form.get("port_name").trim();
                if port.is_empty() {
                    self.tr_args("{protocol} · no port selected", &[("protocol", name)])
                } else {
                    let baud = self.form.get("baud_rate").trim();
                    let baud = if baud.is_empty() { "115200" } else { baud };
                    self.tr_args(
                        "{protocol} · {port} · {baud} baud",
                        &[("protocol", name), ("port", port), ("baud", baud)],
                    )
                }
            }
            _ => {
                let host = self.form.get("host").trim();
                if host.is_empty() {
                    return self.tr_args("{protocol} · no host yet", &[("protocol", name)]);
                }
                let user = self.form.get("username").trim();
                let port = self.form.get("port").trim();
                let port = if port.is_empty() {
                    default_port(kind)
                } else {
                    port
                };
                let target = if user.is_empty() {
                    format!("{host}:{port}")
                } else {
                    format!("{user}@{host}:{port}")
                };
                self.tr_args(
                    "{protocol} · {target}",
                    &[("protocol", name), ("target", target.as_str())],
                )
            }
        }
    }

    fn session_profile_from_form(
        &self,
        state: &SessionDialogState,
    ) -> Result<SessionProfile, String> {
        build_session_profile(&self.form, state)
    }

    pub fn session_dialog_save(&mut self, connect: bool, cx: &mut Context<Self>) {
        let Some(Dialog::Session(state)) = self.dialog.clone() else {
            return;
        };
        if state.connecting_tab_id.is_some() {
            return;
        }
        let save_tab_id = state.save_tab_id.clone();
        let connect = connect && save_tab_id.is_none();
        match self.session_profile_from_form(&state) {
            Ok(profile) => match self.service.save_profile(profile) {
                Ok(saved) => {
                    self.refresh_profiles();
                    if let Some(tab_id) = save_tab_id {
                        if let Some(session) = self.sessions.get_mut(&tab_id) {
                            session.profile = saved.clone();
                            if let Some(info) = session.info.as_mut() {
                                info.profile_id = Some(saved.id.clone());
                                info.name = saved.name.clone();
                                info.color = saved.color.clone();
                            }
                        }
                        self.dialog = None;
                        self.form.clear();
                        self.focus_kind = FocusKind::Terminal;
                        self.toast(self.tr_format("Saved session \"{}\"", &[&saved.name]));
                        cx.notify();
                        return;
                    }
                    self.toast(self.tr_format("Saved session \"{}\"", &[&saved.name]));
                    if connect {
                        // Keep the dialog open until the new tab connects.
                        // A failed connection reports its message in the
                        // dialog so the form can be corrected and retried.
                        let before: std::collections::HashSet<String> =
                            self.sessions.keys().cloned().collect();
                        self.open_profile_in_active_pane(saved, cx);
                        let new_id = self
                            .sessions
                            .keys()
                            .find(|id| !before.contains(*id))
                            .cloned();
                        if let Some(Dialog::Session(state)) = self.dialog.as_mut() {
                            state.error = None;
                            state.connecting_tab_id = new_id;
                        }
                        self.focus_kind = FocusKind::Dialog;
                        cx.notify();
                    } else {
                        self.dialog = None;
                        self.form.clear();
                        self.focus_kind = FocusKind::Terminal;
                        cx.notify();
                    }
                }
                Err(error) => {
                    if let Some(Dialog::Session(state)) = self.dialog.as_mut() {
                        state.error = Some(error.to_string());
                    }
                    cx.notify();
                }
            },
            Err(error) => {
                if let Some(Dialog::Session(state)) = self.dialog.as_mut() {
                    state.error = Some(error);
                }
                cx.notify();
            }
        }
    }

    /// Closes the session dialog if the connection it started succeeded.
    pub fn session_dialog_connect_succeeded(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let matches = matches!(
            self.dialog.as_ref(),
            Some(Dialog::Session(state))
                if state.connecting_tab_id.as_deref() == Some(session_id)
        );
        if matches {
            self.dialog = None;
            self.form.clear();
            self.focus_kind = FocusKind::Terminal;
            cx.notify();
        }
    }

    /// Returns true when the failed connection belonged to the open session
    /// dialog, in which case its message is shown inside the dialog.
    pub fn session_dialog_connect_failed(
        &mut self,
        session_id: &str,
        message: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(Dialog::Session(state)) = self.dialog.as_mut() else {
            return false;
        };
        if state.connecting_tab_id.as_deref() != Some(session_id) {
            return false;
        }
        state.connecting_tab_id = None;
        state.error = Some(message.to_string());
        self.focus_kind = FocusKind::Dialog;
        cx.notify();
        true
    }

    // --- dialog key handling ------------------------------------------------

    pub fn handle_dialog_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;

        // A Display Settings field being typed into owns the keyboard: Enter
        // keeps the value, Escape drops it and leaves the dialog open.
        if matches!(self.dialog, Some(Dialog::Display)) && self.display_edit.is_some() {
            if key == "escape" && !mods.modified() {
                self.cancel_display_edit();
            } else if (key == "enter" || key == "tab") && !mods.modified() {
                self.commit_display_edit();
            } else if key == "v" && !mods.alt && !mods.shift && (mods.control || mods.platform) {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.edit_display_text(&text);
                }
            } else if !mods.control
                && !mods.platform
                && let Some(edit) = self.display_edit.as_mut()
            {
                match key {
                    "backspace" => edit.text.backspace(),
                    "delete" => edit.text.delete(),
                    "left" => edit.text.left(),
                    "right" => edit.text.right(),
                    "home" => edit.text.home(),
                    "end" => edit.text.end(),
                    _ => {
                        if let Some(ch) = event.keystroke.key_char.as_deref()
                            && !ch.is_empty()
                            && ch != "\r"
                            && ch != "\n"
                        {
                            self.edit_display_text(ch);
                        }
                    }
                }
            }
            cx.notify();
            return;
        }

        if key == "escape" && !mods.modified() {
            // The update dialog cannot be dismissed with Esc; only its close button or a backdrop click works.
            if matches!(self.dialog, Some(Dialog::Update)) {
                return;
            }
            if matches!(self.dialog, Some(Dialog::Display)) && self.display_font_menu.is_some() {
                self.display_font_menu = None;
                cx.notify();
                return;
            }
            self.cancel_dialog(cx);
            return;
        }

        if matches!(self.dialog, Some(Dialog::Display)) {
            if key == "enter" && !mods.modified() {
                self.apply_display_settings(cx);
            }
            return;
        }

        if key == "tab" {
            self.form.cycle(mods.shift);
            cx.notify();
            return;
        }

        if key == "enter" && !mods.modified() {
            match self.dialog.as_ref() {
                Some(Dialog::HostKey { .. }) => self.cancel_dialog(cx),
                Some(Dialog::PasteWarning { .. }) => {
                    let remember = self.paste_warning_remember;
                    self.confirm_paste_warning(remember, cx);
                }
                _ => self.confirm_dialog(window, cx),
            }
            return;
        }

        // Some dialogs answer to specific keys before text editing.
        match self.dialog.as_mut() {
            Some(Dialog::SshConfig { preview, selected }) => {
                if key == "space" {
                    if selected.len() == preview.entries.len() {
                        selected.clear();
                    } else {
                        for entry in &preview.entries {
                            selected.insert(entry.alias.clone());
                        }
                    }
                    cx.notify();
                    return;
                }
            }
            Some(Dialog::Shortcuts { .. }) if key == "backspace" && !mods.modified() => {
                // Clear the selected command's binding via the UI; keys
                // are otherwise reserved for recording.
                cx.notify();
                return;
            }
            _ => {}
        }

        if key == "v" && !mods.alt && !mods.shift && (mods.control || mods.platform) {
            let active_key = self.form.active.clone();
            if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) {
                let numeric = matches!(active_key.as_deref(), Some("baud_rate") | Some("port"));
                let pasted: String = if numeric {
                    pasted.chars().filter(|c| c.is_ascii_digit()).collect()
                } else {
                    pasted.replace(['\r', '\n'], " ")
                };
                if let Some(text) = self.form.active_text_mut() {
                    text.insert(&pasted);
                }
            }
            cx.notify();
            return;
        }

        if !mods.control && !mods.platform {
            let active_key = self.form.active.clone();
            if let Some(text) = self.form.active_text_mut() {
                match key {
                    "backspace" => text.backspace(),
                    "delete" => text.delete(),
                    "left" => text.left(),
                    "right" => text.right(),
                    "home" => text.home(),
                    "end" => text.end(),
                    "up" | "down" => {
                        self.form.cycle(key == "up");
                    }
                    _ => {
                        if let Some(ch) = event.keystroke.key_char.as_deref() {
                            let numeric =
                                matches!(active_key.as_deref(), Some("baud_rate") | Some("port"));
                            if !ch.is_empty()
                                && ch != "\r"
                                && ch != "\n"
                                && (!numeric || ch.chars().all(|c| c.is_ascii_digit()))
                            {
                                text.insert(ch);
                            }
                        }
                    }
                }
                cx.notify();
            }
        }
    }

    pub fn cancel_dialog(&mut self, cx: &mut Context<Self>) {
        let dialog = self.dialog.take();
        let mut restore_display = false;
        match dialog {
            Some(Dialog::HostKey {
                change, session_id, ..
            }) => {
                let _ = change;
                self.close_session_now(&session_id, cx);
            }
            Some(Dialog::Auth { prompt }) => {
                let _ = self.service.answer_auth_prompt(&prompt.id, None);
                self.focus_kind = FocusKind::Terminal;
            }
            Some(Dialog::Shortcuts { .. }) => {
                self.shortcuts_draft = None;
            }
            Some(Dialog::Display) => {
                self.discard_display_draft();
                self.display_font_menu = None;
            }
            Some(Dialog::Input(dialog)) => match dialog.action {
                crate::state::InputAction::XmodemSend { session_id, .. }
                | crate::state::InputAction::XmodemReceive { session_id } => {
                    if let Some(session) = self.sessions.get(&session_id) {
                        session.xmodem.release();
                    }
                }
                crate::state::InputAction::ZmodemSendFiles { respond, .. } => {
                    let _ = respond.try_send(Vec::new());
                }
                crate::state::InputAction::ZmodemOffer { respond, .. } => {
                    let _ = respond.try_send(None);
                }
                crate::state::InputAction::DisplayBackgroundPath => {
                    restore_display = self.display_draft.is_some();
                }
                _ => {}
            },
            _ => {}
        }
        self.dialog = if restore_display {
            Some(Dialog::Display)
        } else {
            None
        };
        self.form.clear();
        self.paste_warning_remember = false;
        self.dialog_attention = false;
        self.dialog_drag = None;
        self.dialog_offset = (0.0, 0.0);
        if self.focus_kind == FocusKind::Dialog {
            self.focus_kind = if restore_display {
                FocusKind::Dialog
            } else {
                FocusKind::Terminal
            };
        }
        cx.notify();
    }

    pub fn confirm_paste_warning(&mut self, remember: bool, cx: &mut Context<Self>) {
        let Some(Dialog::PasteWarning { session_id, text }) = self.dialog.take() else {
            return;
        };
        if remember {
            self.settings.paste_warning = false;
            self.save_settings();
        }
        self.paste_warning_remember = false;
        self.focus_kind = FocusKind::Terminal;
        self.paste_text(session_id, text, true, cx);
        cx.notify();
    }

    pub fn begin_dialog_drag(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        self.dialog_drag = Some((x, y));
        cx.notify();
    }

    pub fn dialog_drag_move(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some((last_x, last_y)) = self.dialog_drag else {
            return;
        };
        self.dialog_offset.0 += x - last_x;
        self.dialog_offset.1 += y - last_y;
        let max_x = (self.window_size.0 * 0.5 - 120.0).max(0.0);
        let max_y = (self.window_size.1 * 0.5 - 80.0).max(0.0);
        self.dialog_offset.0 = self.dialog_offset.0.clamp(-max_x, max_x);
        self.dialog_offset.1 = self.dialog_offset.1.clamp(-max_y, max_y);
        self.dialog_drag = Some((x, y));
        cx.notify();
    }

    pub fn end_dialog_drag(&mut self) {
        self.dialog_drag = None;
    }

    pub fn flash_dialog_attention(&mut self, cx: &mut Context<Self>) {
        self.dialog_attention = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(180))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.dialog_attention = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn confirm_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.clone() else {
            return;
        };
        let _ = window;
        match dialog {
            Dialog::Session(_) => self.session_dialog_save(true, cx),
            Dialog::HostKey {
                change,
                session_id,
                profile,
                pane_id,
            } => {
                if let Err(error) = self.service.accept_host_key(&change.id) {
                    self.toast(self.tr_args(
                        "Could not accept host key: {error}",
                        &[("error", &error.to_string())],
                    ));
                    cx.notify();
                    return;
                }
                self.dialog = None;
                let _ = pane_id;
                self.reconnect_session(&session_id, cx);
                let _ = profile;
                self.focus_kind = FocusKind::Terminal;
                cx.notify();
            }
            Dialog::Auth { prompt } => {
                let mut responses = Vec::new();
                for i in 0..prompt.prompts.len() {
                    let key = format!("auth-{i}");
                    responses.push(self.form.get(&key).to_string());
                }
                if let Err(error) = self.service.answer_auth_prompt(&prompt.id, Some(responses)) {
                    self.toast(self.tr_args(
                        "Could not answer authentication prompt: {error}",
                        &[("error", &error.to_string())],
                    ));
                    cx.notify();
                    return;
                }
                self.dialog = None;
                self.form.clear();
                self.focus_kind = FocusKind::Terminal;
                cx.notify();
            }
            Dialog::ConfirmClose { session_ids } => {
                self.dialog = None;
                for id in session_ids {
                    self.close_session_now(&id, cx);
                }
            }
            Dialog::ConfirmQuit => {
                self.dialog = None;
                self.quit_now(cx);
            }
            Dialog::ConfirmDeleteProfile { id, .. } => {
                self.dialog = None;
                self.delete_profile_confirmed(&id, cx);
            }
            Dialog::ConfirmDeleteGroup { id, .. } => {
                self.dialog = None;
                self.delete_group_confirmed(&id, cx);
            }
            Dialog::GroupName {
                kind,
                parent_id,
                editing_id,
                ..
            } => {
                let name = self.form.get("name").trim().to_string();
                if name.is_empty() {
                    if let Some(Dialog::GroupName { error, .. }) = self.dialog.as_mut() {
                        *error = Some("Enter a group name.".into());
                    }
                    cx.notify();
                    return;
                }
                let group = SessionGroup {
                    id: editing_id.clone().unwrap_or_default(),
                    name,
                    kind,
                    parent_id,
                };
                match self.service.save_session_group(group) {
                    Ok(saved) => {
                        self.dialog = None;
                        self.form.clear();
                        self.focus_kind = FocusKind::Terminal;
                        self.refresh_profiles();
                        // A new group is empty, so make sure its heading and
                        // every ancestor are open to show it.
                        self.expand_ancestors_for_group(saved.kind, saved.parent_id.as_deref());
                        // Open the renamed group's ancestors as well; harmless
                        // for the group itself and matches the tree state in
                        // React after a create.
                        if editing_id.is_some() {
                            self.set_tree_node_open(format!("group:{}", saved.id), true);
                        }
                    }
                    Err(error) => {
                        let message = self.tr_args(
                            "Could not save group: {error}",
                            &[("error", &error.to_string())],
                        );
                        if let Some(Dialog::GroupName { error: slot, .. }) = self.dialog.as_mut() {
                            *slot = Some(message);
                        }
                    }
                }
                cx.notify();
            }
            Dialog::ConfirmDeleteFiles { side, entries } => {
                self.dialog = None;
                self.delete_entries_now(side, entries, cx);
            }
            Dialog::ConfirmReplaceBatch {
                local,
                remote,
                items,
                upload,
                dest_dir,
                ..
            } => {
                self.dialog = None;
                self.perform_batch_confirm(local, remote, items, upload, dest_dir, cx);
            }
            Dialog::Settings => {
                let _ = self.settings.save();
                self.dialog = None;
                self.focus_kind = FocusKind::Terminal;
                self.refresh_terminal_sizes(cx);
            }
            Dialog::Display => self.apply_display_settings(cx),
            Dialog::Update => {
                self.dialog = None;
                self.focus_kind = FocusKind::Terminal;
            }
            Dialog::Shortcuts { .. } => {
                if let Some(draft) = self.shortcuts_draft.take() {
                    self.settings.shortcuts = draft;
                    let _ = self.settings.save();
                }
                self.dialog = None;
                self.focus_kind = FocusKind::Terminal;
                cx.notify();
            }
            Dialog::About => {
                self.dialog = None;
                self.focus_kind = FocusKind::Terminal;
                cx.notify();
            }
            Dialog::Message { .. } => {
                self.dialog = None;
                self.focus_kind = FocusKind::Terminal;
                if let Some((session_id, pane)) = self.pending_tmux_close.take()
                    && let Some(tmux) = self
                        .sessions
                        .get_mut(&session_id)
                        .and_then(|session| session.tmux.as_mut())
                {
                    tmux.close_pane_of(&pane);
                }
                cx.notify();
            }
            Dialog::PasteWarning { .. } => {
                let remember = self.paste_warning_remember;
                self.confirm_paste_warning(remember, cx);
            }
            Dialog::Input(_) => {
                self.submit_dialog_input(cx);
            }
            Dialog::ImportSessions { data, path } => {
                let _ = path;
                self.dialog = None;
                match self.service.import_app_data(data) {
                    Ok(summary) => {
                        self.refresh_profiles();
                        self.refresh_sender_commands();
                        let body = self.tr_args(
                            "{profiles} session(s), {groups} group(s) and {commands} sender command(s) imported. {skipped} sender command(s) skipped.",
                            &[
                                ("profiles", &summary.profiles.to_string()),
                                ("groups", &summary.groups.to_string()),
                                ("commands", &summary.sender_commands.to_string()),
                                ("skipped", &summary.skipped_sender_commands.to_string()),
                            ],
                        );
                        self.open_message("Sessions imported", body, cx);
                    }
                    Err(error) => self.toast(
                        self.tr_args("Import failed: {error}", &[("error", &error.to_string())]),
                    ),
                }
            }
            Dialog::SshConfig { preview, selected } => {
                self.dialog = None;
                let aliases: Vec<String> = selected.into_iter().collect();
                let path = preview.path.clone();
                let service = self.service.clone();
                // Parsing the config and rewriting the store is disk work; keep
                // it off the UI thread.
                let handle = crate::state::runtime().spawn_blocking(move || {
                    service
                        .import_ssh_config(&path, aliases, None)
                        .map_err(|error| error.to_string())
                });
                cx.spawn(async move |this, cx| {
                    let result = handle.await;
                    let _ = this.update(cx, |app, cx| {
                        match result {
                            Ok(Ok(summary)) => {
                                app.refresh_profiles();
                                let mut body = app.tr_args(
                                    "{added} added, {updated} updated, {jumps} jump host(s) created.",
                                    &[
                                        ("added", &summary.added.to_string()),
                                        ("updated", &summary.updated.to_string()),
                                        ("jumps", &summary.jump_hosts.to_string()),
                                    ],
                                );
                                if !summary.warnings.is_empty() {
                                    let warnings: Vec<String> = summary
                                        .warnings
                                        .iter()
                                        .map(|warning| localize_ssh_warning(app.lang(), warning))
                                        .collect();
                                    body.push_str("\n\n");
                                    body.push_str(&warnings.join("\n"));
                                }
                                app.open_message("SSH config imported", body, cx);
                            }
                            Ok(Err(error)) => app.toast(app.tr_args(
                                "Import failed: {error}",
                                &[("error", &error)],
                            )),
                            Err(error) => app.toast(app.tr_args(
                                "Import failed: {error}",
                                &[("error", &error.to_string())],
                            )),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Dialog::ConfirmClearHistory => {
                self.dialog = None;
                match self.service.clear_command_history() {
                    Ok(()) => self.toast("Command history cleared"),
                    Err(error) => self.toast(self.tr_args(
                        "Could not clear history: {error}",
                        &[("error", &error.to_string())],
                    )),
                }
                cx.notify();
            }
            Dialog::ConfirmImportSettings { value } => {
                self.dialog = None;
                let old_image = self.settings.background_image.clone();
                self.settings.import_value(&value);
                let _ = self.settings.save();
                self.apply_settings_live_change(old_image, cx);
                self.toast("Settings imported");
                cx.notify();
            }
            Dialog::ConfirmResetSettings => {
                self.dialog = None;
                let old_image = self.settings.background_image.clone();
                self.settings = crate::settings::Settings::default();
                let _ = self.settings.save();
                self.apply_settings_live_change(old_image, cx);
                self.toast("Settings restored to defaults");
            }
        }
    }

    pub fn submit_dialog_input(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Input(dialog)) = self.dialog.clone() else {
            return;
        };
        match self.submit_input_action(&dialog.action, cx) {
            Ok(()) => {
                let reopen_display = matches!(self.dialog, Some(Dialog::Display));
                if matches!(self.dialog, Some(Dialog::Input(_))) {
                    self.dialog = None;
                }
                self.form.clear();
                self.focus_kind = if reopen_display {
                    FocusKind::Dialog
                } else {
                    FocusKind::Terminal
                };
                cx.notify();
            }
            Err(error) => {
                if let Some(Dialog::Input(dialog)) = self.dialog.as_mut() {
                    dialog.error = Some(error);
                }
                cx.notify();
            }
        }
    }

    // --- dialog helpers used by the UI --------------------------------------

    pub fn open_group_name_dialog(
        &mut self,
        kind: SessionKind,
        parent_id: Option<String>,
        editing_id: Option<String>,
        current: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.form.clear();
        self.form.set("name", current.unwrap_or_default());
        self.form.active = Some("name".into());
        self.dialog = Some(Dialog::GroupName {
            kind,
            parent_id,
            editing_id,
            error: None,
        });
        self.focus_kind = FocusKind::Dialog;
        cx.notify();
    }

    pub fn delete_profile_confirmed(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.service.delete_profile(id) {
            Ok(()) => {
                self.refresh_profiles();
                self.refresh_sender_commands();
            }
            Err(error) => self.toast(self.tr_args(
                "Failed to delete session: {error}",
                &[("error", &error.to_string())],
            )),
        }
        cx.notify();
    }

    pub fn delete_group_confirmed(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.service.delete_session_group(id) {
            Ok(()) => {
                self.refresh_profiles();
                self.refresh_sender_commands();
            }
            Err(error) => self.toast(self.tr_args(
                "Failed to delete group: {error}",
                &[("error", &error.to_string())],
            )),
        }
        cx.notify();
    }

    pub fn session_dialog_error(&self) -> Option<String> {
        match &self.dialog {
            Some(Dialog::Session(state)) => state.error.clone(),
            Some(Dialog::Input(dialog)) => dialog.error.clone(),
            _ => None,
        }
    }

    pub fn dialog_is(&self, f: impl Fn(&Dialog) -> bool) -> bool {
        self.dialog.as_ref().map(f).unwrap_or(false)
    }
}

/// Shared by dialogs and the sender: parses the line ending suffix selector.
pub fn ending_from_str(value: &str) -> LineEnding {
    match value {
        "crlf" => LineEnding::Crlf,
        "none" => LineEnding::None,
        _ => LineEnding::Lf,
    }
}

pub fn ending_to_str(ending: LineEnding) -> &'static str {
    match ending {
        LineEnding::None => "none",
        LineEnding::Lf => "lf",
        LineEnding::Crlf => "crlf",
    }
}

pub fn scope_label(lang: &str, scope: &CommandScope) -> String {
    match scope {
        CommandScope::Global => crate::i18n::t(lang, "Everywhere").to_string(),
        CommandScope::Kind { kind } => crate::i18n::translate(
            lang,
            "All {kind}",
            &[("kind", crate::i18n::t(lang, crate::state::kind_label(*kind)))],
        ),
        CommandScope::Group { id } => {
            crate::i18n::translate(lang, "Group {name}", &[("name", id)])
        }
        CommandScope::Profile { id } => {
            crate::i18n::translate(lang, "Profile {name}", &[("name", id)])
        }
    }
}

/// Convenience used by the settings dialog to cycle a theme.
pub fn next_theme(theme: ThemeMode) -> ThemeMode {
    match theme {
        ThemeMode::Dark => ThemeMode::Light,
        ThemeMode::Light => ThemeMode::SerialxDark,
        ThemeMode::SerialxDark => ThemeMode::SerialxLight,
        ThemeMode::SerialxLight => ThemeMode::Dark,
    }
}

/// Creates a fresh editable field pre-filled with `value`.
pub fn editable(value: impl Into<String>) -> EditableText {
    EditableText::new(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::default_profile;

    fn session_state(kind: SessionKind) -> SessionDialogState {
        SessionDialogState {
            editing_id: None,
            save_tab_id: None,
            kind,
            group_id: None,
            color: None,
            show_secrets: false,
            error: None,
            connecting_tab_id: None,
        }
    }

    fn base_form(kind: SessionKind) -> FormState {
        let mut form = FormState::new();
        form.set("name", "");
        form.set("color", "");
        form.set("encoding", "");
        form.set("backspace", "delete");
        form.set("locale", "");
        form.set_bool("record", false);
        form.set("record_dir", "");
        form.set_bool("confirm_close", true);
        form.set("shell", "");
        form.set("cwd", "");
        form.set("host", "");
        form.set(
            "port",
            match kind {
                SessionKind::Ssh | SessionKind::Sftp => "22",
                SessionKind::Ftp => "21",
                SessionKind::Telnet => "23",
                _ => "",
            },
        );
        form.set("username", "");
        form.set("auth", "password");
        form.set("password", "");
        form.set("private_key_path", "");
        form.set("passphrase", "");
        form.set("jump_profile_id", "");
        form.set_bool("auto_sftp", true);
        form.set_bool("legacy_compat", false);
        form.set("port_name", "");
        form.set("baud_rate", "115200");
        form.set("data_bits", "8");
        form.set("stop_bits", "1");
        form.set("parity", "none");
        form.set("flow_control", "none");
        form
    }

    #[test]
    fn ssh_profile_normalizes_blank_fields_like_react() {
        let state = session_state(SessionKind::Ssh);
        let form = base_form(SessionKind::Ssh);
        let profile = build_session_profile(&form, &state).expect("blank host is savable");
        assert_eq!(profile.kind, SessionKind::Ssh);
        assert_eq!(profile.name, "ssh");
        assert_eq!(profile.host, None);
        assert_eq!(profile.port, Some(22));
        assert_eq!(profile.auth, Some(AuthKind::Password));
        assert_eq!(profile.auto_sftp, Some(true));
        assert_eq!(profile.confirm_close, Some(true));
        assert_eq!(profile.encoding, None);
        assert_eq!(profile.locale, None);
        assert_eq!(profile.backspace, None);
        assert_eq!(profile.jump_profile_id, None);
    }

    #[test]
    fn ssh_profile_keeps_public_key_settings_and_jump_host() {
        let mut state = session_state(SessionKind::Ssh);
        state.editing_id = Some("saved-1".into());
        state.group_id = Some("g1".into());
        let mut form = base_form(SessionKind::Ssh);
        form.set("host", "server.example.com");
        form.set("port", "2222");
        form.set("username", "alice");
        form.set("auth", "key");
        form.set("private_key_path", "~/.ssh/id_ed25519");
        form.set("passphrase", "secret pass");
        form.set("jump_profile_id", "jump-1");
        form.set_bool("auto_sftp", false);
        form.set_bool("legacy_compat", true);
        form.set("encoding", "GBK");
        form.set("locale", "en_US.UTF-8");
        form.set("backspace", "controlH");
        form.set_bool("record", true);
        form.set("record_dir", "/tmp/logs");
        let profile = build_session_profile(&form, &state).unwrap();
        assert_eq!(profile.id, "saved-1");
        assert_eq!(profile.name, "server.example.com");
        assert_eq!(profile.host.as_deref(), Some("server.example.com"));
        assert_eq!(profile.port, Some(2222));
        assert_eq!(profile.username.as_deref(), Some("alice"));
        assert_eq!(profile.auth, Some(AuthKind::PublicKey));
        assert_eq!(
            profile.private_key_path.as_deref(),
            Some("~/.ssh/id_ed25519")
        );
        assert_eq!(profile.passphrase.as_deref(), Some("secret pass"));
        assert_eq!(profile.jump_profile_id.as_deref(), Some("jump-1"));
        assert_eq!(profile.auto_sftp, Some(false));
        assert!(profile.legacy_compat);
        assert_eq!(profile.encoding.as_deref(), Some("gbk"));
        assert_eq!(profile.locale.as_deref(), Some("en_US.UTF-8"));
        assert_eq!(profile.backspace.as_deref(), Some("controlH"));
        assert!(profile.record);
        assert_eq!(profile.record_dir.as_deref(), Some("/tmp/logs"));
        assert_eq!(profile.group_id.as_deref(), Some("g1"));
    }

    #[test]
    fn locale_is_validated_and_only_kept_for_local_shell_and_ssh() {
        let mut form = base_form(SessionKind::Ssh);
        form.set("locale", "not a locale!");
        let state = session_state(SessionKind::Ssh);
        let err = build_session_profile(&form, &state).unwrap_err();
        assert_eq!(
            err,
            "Locale must be a locale name such as en_US.UTF-8 or C.UTF-8."
        );

        form.set("locale", "C.UTF-8");
        assert_eq!(
            build_session_profile(&form, &state)
                .unwrap()
                .locale
                .as_deref(),
            Some("C.UTF-8")
        );
        // Telnet does not carry a locale even if the form has one left over.
        let telnet = build_session_profile(&form, &session_state(SessionKind::Telnet)).unwrap();
        assert_eq!(telnet.locale, None);
    }

    #[test]
    fn serial_profile_allows_missing_port_but_validates_baud() {
        let state = session_state(SessionKind::Serial);
        let mut form = base_form(SessionKind::Serial);
        let profile = build_session_profile(&form, &state).expect("no port is savable");
        assert_eq!(profile.name, "serial");
        assert_eq!(profile.port_name, None);
        assert_eq!(profile.baud_rate, Some(115200));
        assert_eq!(profile.data_bits, Some(8));
        assert_eq!(profile.stop_bits, Some(1));
        assert_eq!(profile.parity.as_deref(), Some("none"));
        assert_eq!(profile.flow_control.as_deref(), Some("none"));

        for bad in ["", "0", "not-a-number", "4294967296"] {
            form.set("baud_rate", bad);
            let err = build_session_profile(&form, &state).unwrap_err();
            assert_eq!(
                err,
                "Baud rate must be a positive whole number up to 4294967295."
            );
        }
        form.set("baud_rate", "921600");
        form.set("port_name", "/dev/ttyUSB0");
        form.set("data_bits", "7");
        form.set("stop_bits", "2");
        form.set("parity", "even");
        form.set("flow_control", "hardware");
        let profile = build_session_profile(&form, &state).unwrap();
        assert_eq!(profile.name, "/dev/ttyUSB0");
        assert_eq!(profile.port_name.as_deref(), Some("/dev/ttyUSB0"));
        assert_eq!(profile.baud_rate, Some(921600));
        assert_eq!(profile.data_bits, Some(7));
        assert_eq!(profile.stop_bits, Some(2));
        assert_eq!(profile.parity.as_deref(), Some("even"));
        assert_eq!(profile.flow_control.as_deref(), Some("hardware"));
    }

    #[test]
    fn telnet_and_ftp_drop_ssh_only_options() {
        for kind in [SessionKind::Telnet, SessionKind::Ftp] {
            let state = session_state(kind);
            let mut form = base_form(kind);
            form.set("host", "device.local");
            form.set("username", "  bob  ");
            form.set("auth", "key");
            form.set("private_key_path", "~/.ssh/id_ed25519");
            form.set("passphrase", "x");
            form.set("jump_profile_id", "jump-1");
            form.set_bool("legacy_compat", true);
            form.set("password", "pw");
            let profile = build_session_profile(&form, &state).unwrap();
            assert_eq!(profile.auth, None);
            assert_eq!(profile.private_key_path, None);
            assert_eq!(profile.passphrase, None);
            assert_eq!(profile.jump_profile_id, None);
            assert!(!profile.legacy_compat);
            assert_eq!(profile.auto_sftp, None);
            assert_eq!(profile.password.as_deref(), Some("pw"));
            if kind == SessionKind::Telnet {
                // Telnet trims the username typed at the prompt.
                assert_eq!(profile.username.as_deref(), Some("bob"));
                assert_eq!(profile.port, Some(23));
            } else {
                // FTP keeps the username as typed (matching React's normalized()).
                assert_eq!(profile.username.as_deref(), Some("  bob  "));
                assert_eq!(profile.port, Some(21));
            }
        }
    }

    #[test]
    fn file_sessions_drop_terminal_and_recording_fields() {
        let state = session_state(SessionKind::Sftp);
        let mut form = base_form(SessionKind::Sftp);
        form.set("host", "files.example.com");
        form.set("auth", "agent");
        form.set("encoding", "gbk");
        form.set("locale", "C.UTF-8");
        form.set("backspace", "controlH");
        form.set_bool("record", true);
        form.set("record_dir", "/tmp/logs");
        form.set_bool("legacy_compat", true);
        let profile = build_session_profile(&form, &state).unwrap();
        assert_eq!(profile.encoding, None);
        assert_eq!(profile.locale, None);
        assert_eq!(profile.backspace, None);
        assert!(!profile.record);
        assert_eq!(profile.record_dir, None);
        assert_eq!(profile.auth, Some(AuthKind::Agent));
        assert!(profile.legacy_compat);
        // auto_sftp is the SSH shell's choice only.
        assert_eq!(profile.auto_sftp, None);
    }

    #[test]
    fn port_zero_falls_back_to_kind_default() {
        let mut form = base_form(SessionKind::Ssh);
        form.set("port", "0");
        let profile = build_session_profile(&form, &session_state(SessionKind::Ssh)).unwrap();
        assert_eq!(profile.port, Some(22));
        form.set("port", "99999");
        assert!(build_session_profile(&form, &session_state(SessionKind::Ssh)).is_err());
    }

    #[test]
    fn jump_host_choices_filter_transports_self_and_cycles() {
        let mut a = default_profile(SessionKind::Ssh, None);
        a.id = "a".into();
        a.name = "Bastion".into();
        a.username = Some("ops".into());
        a.host = Some("bastion.example.com".into());
        a.port = Some(2222);
        a.jump_profile_id = Some("b".into());

        let mut b = default_profile(SessionKind::Sftp, None);
        b.id = "b".into();
        b.name = "Files".into();
        b.host = Some("files.example.com".into());
        b.jump_profile_id = Some("a".into());

        let mut local = default_profile(SessionKind::Local, None);
        local.id = "local".into();
        local.name = "Local".into();

        let mut telnet = default_profile(SessionKind::Telnet, None);
        telnet.id = "telnet".into();
        telnet.name = "Switch".into();

        let profiles = vec![a, b, local, telnet];
        // Editing "a": "b" leads back to "a", so neither is offered; local and
        // telnet are not SSH transports.
        assert!(jump_host_choices(&profiles, Some("a")).is_empty());

        // Editing a fresh session: both transports are offered with their
        // "name — user@host:port" labels.
        let choices = jump_host_choices(&profiles, None);
        assert_eq!(
            choices,
            vec![
                (
                    "a".to_string(),
                    "Bastion — ops@bastion.example.com:2222".to_string()
                ),
                ("b".to_string(), "Files — @files.example.com:22".to_string()),
            ]
        );
    }
}
