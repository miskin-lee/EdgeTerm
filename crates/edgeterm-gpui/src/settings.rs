//! GPUI-specific settings persisted beside the core data files.

use std::path::PathBuf;
use std::sync::{OnceLock, mpsc};

use serde::{Deserialize, Serialize};

use edgeterm_core::error::AppError;
use edgeterm_core::store;

use crate::panel_dock::{DockSlot, PanelDocks, PanelName};
use crate::shortcuts::ShortcutTable;
use crate::theme::ThemeMode;

enum SettingsJob {
    Save(PathBuf, String),
    Flush(mpsc::Sender<()>),
}

/// Single ordered writer for the GPUI settings file. One thread keeps rapid
/// saves in order; the caller only pays for serialization.
fn settings_writer() -> &'static mpsc::Sender<SettingsJob> {
    static WRITER: OnceLock<mpsc::Sender<SettingsJob>> = OnceLock::new();
    WRITER.get_or_init(|| {
        let (sender, queue) = mpsc::channel::<SettingsJob>();
        let _ = std::thread::Builder::new()
            .name("edgeterm-settings".into())
            .spawn(move || {
                while let Ok(job) = queue.recv() {
                    match job {
                        SettingsJob::Save(path, text) => {
                            if let Err(error) = write_settings_file(&path, &text) {
                                edgeterm_core::logging::record(
                                    "WARN",
                                    format_args!(
                                        "could not save GPUI settings to {}: {error}",
                                        path.display()
                                    ),
                                );
                            }
                        }
                        SettingsJob::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            });
        sender
    })
}

fn write_settings_file(path: &std::path::Path, text: &str) -> edgeterm_core::error::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    store::write_owner_only(path, text)
}

fn default_true() -> bool {
    true
}
fn default_font_size() -> f32 {
    14.0
}
fn default_panel_font_size() -> f32 {
    12.0
}
fn default_background_fit() -> String {
    "cover".into()
}
fn default_line_height() -> f32 {
    1.25
}
fn default_backspace() -> String {
    "delete".into()
}
fn default_cursor_style() -> String {
    "block".into()
}
fn default_program_clipboard() -> String {
    "ask".into()
}
fn default_right_click() -> String {
    #[cfg(target_os = "macos")]
    {
        "menu".into()
    }
    #[cfg(not(target_os = "macos"))]
    {
        "copyPaste".into()
    }
}

fn default_copy_on_select() -> bool {
    #[cfg(target_os = "macos")]
    {
        false
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

fn default_show_filer() -> bool {
    false
}
fn default_show_sender() -> bool {
    false
}
fn default_scrollback() -> u32 {
    20000
}
fn default_save_level() -> String {
    "global".into()
}

fn default_repeat_every() -> u64 {
    60
}
fn default_sidebar_width() -> f32 {
    220.0
}
fn default_bottom_height() -> f32 {
    160.0
}
fn default_background_opacity() -> u8 {
    100
}

pub const SIDEBAR_MIN: f32 = 150.0;
pub const SIDEBAR_MAX: f32 = 720.0;
pub const BOTTOM_MIN: f32 = 80.0;
pub const BOTTOM_MIN_SENDER: f32 = 160.0;
pub const BOTTOM_MAX: f32 = 600.0;
pub const SENDER_COMPACT_H: f32 = 42.0;
pub const PANEL_FONT_MIN: f32 = 9.0;
pub const PANEL_FONT_MAX: f32 = 18.0;
pub const PANEL_FONT_DEFAULT: f32 = 12.0;
pub const BUFFER_FONT_MIN: f32 = 8.0;
pub const BUFFER_FONT_MAX: f32 = 32.0;
pub const BUFFER_FONT_DEFAULT: f32 = 14.0;
pub const SCROLLBACK_MAX: u32 = 1_000_000;
pub const SCROLLBACK_DEFAULT: u32 = 20_000;
pub const BACKGROUND_OPACITY_DEFAULT: u8 = 100;
/// A first backdrop starts here: low enough that the image is visible.
pub const BACKGROUND_OPACITY_FIRST: u8 = 85;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default)]
    pub font_family: Option<String>,
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    #[serde(default = "default_panel_font_size")]
    pub panel_font_size: f32,
    #[serde(default)]
    pub panel_font_family: Option<String>,
    #[serde(default = "default_line_height")]
    pub line_height: f32,
    /// Only set after the user picks a language; when `None` the UI follows
    /// the system language detected at startup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_language: Option<String>,
    /// Optional custom directory containing i18n config and locale files.
    #[serde(default)]
    pub i18n_dir: Option<String>,
    #[serde(default = "default_true")]
    pub cursor_blink: bool,
    #[serde(default = "default_cursor_style")]
    pub cursor_style: String,
    #[serde(default = "default_copy_on_select")]
    pub copy_on_select: bool,
    #[serde(default = "default_true")]
    pub paste_warning: bool,
    #[serde(default = "default_program_clipboard")]
    pub program_clipboard: String,
    #[serde(default = "default_true")]
    pub confirm_close: bool,
    #[serde(default = "default_true")]
    pub quit_confirm: bool,
    #[serde(default = "default_scrollback")]
    pub terminal_scrollback: u32,
    #[serde(default)]
    pub suggestions_enabled: bool,
    #[serde(default = "default_true")]
    pub show_timestamps: bool,
    #[serde(default = "default_true")]
    pub show_line_numbers: bool,
    #[serde(default = "default_true")]
    pub semantic_highlight: bool,
    #[serde(default = "default_right_click")]
    pub right_click: String,
    #[serde(default)]
    pub default_encoding: Option<String>,
    #[serde(default)]
    pub default_locale: Option<String>,
    #[serde(default = "default_backspace")]
    pub default_backspace: String,
    #[serde(default)]
    pub default_record: bool,
    #[serde(default)]
    pub record_dir: Option<String>,
    #[serde(default = "default_true")]
    pub show_session_panel: bool,
    #[serde(default = "default_show_filer")]
    pub show_filer_panel: bool,
    #[serde(default = "default_show_sender")]
    pub show_sender_panel: bool,
    #[serde(default)]
    pub show_monitor_panel: bool,
    #[serde(default)]
    pub panel_docks: PanelDocks,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default = "default_sidebar_width")]
    pub right_sidebar_width: f32,
    #[serde(default = "default_bottom_height")]
    pub bottom_height: f32,
    #[serde(default)]
    pub sender_collapsed: bool,
    #[serde(default = "default_background_opacity")]
    pub background_opacity: u8,
    #[serde(default)]
    pub background_image: Option<String>,
    #[serde(default = "default_background_fit")]
    pub background_fit: String,
    #[serde(default)]
    pub sender_repeat_every: u64,
    #[serde(default)]
    pub sender_repeat_times: u32,
    /// Scope level the Sender last saved with: profile, group, kind, global.
    #[serde(default = "default_save_level")]
    pub sender_save_level: String,
    #[serde(default)]
    pub shortcuts: ShortcutTable,
    #[serde(default)]
    pub window_width: Option<f32>,
    #[serde(default)]
    pub window_height: Option<f32>,
    /// Applications the user has opened files with, most recent first.
    #[serde(default)]
    pub open_with_apps: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            font_family: None,
            font_size: default_font_size(),
            panel_font_size: default_panel_font_size(),
            panel_font_family: None,
            line_height: default_line_height(),
            ui_language: None,
            i18n_dir: None,
            cursor_blink: true,
            cursor_style: default_cursor_style(),
            copy_on_select: default_copy_on_select(),
            paste_warning: true,
            program_clipboard: default_program_clipboard(),
            confirm_close: true,
            quit_confirm: true,
            terminal_scrollback: default_scrollback(),
            suggestions_enabled: false,
            show_timestamps: true,
            show_line_numbers: true,
            semantic_highlight: true,
            right_click: default_right_click(),
            default_encoding: None,
            default_locale: None,
            default_backspace: default_backspace(),
            default_record: false,
            record_dir: None,
            show_session_panel: true,
            show_filer_panel: false,
            show_sender_panel: false,
            show_monitor_panel: false,
            panel_docks: PanelDocks::default(),
            sidebar_width: default_sidebar_width(),
            right_sidebar_width: default_sidebar_width(),
            bottom_height: default_bottom_height(),
            sender_collapsed: false,
            background_opacity: default_background_opacity(),
            background_image: None,
            background_fit: default_background_fit(),
            sender_repeat_every: default_repeat_every(),
            sender_repeat_times: 0,
            sender_save_level: default_save_level(),
            shortcuts: ShortcutTable::defaults(),
            window_width: None,
            window_height: None,
            open_with_apps: Vec::new(),
        }
    }
}

/// Deep-merges `patch` into `base`: objects merge key by key, anything else is
/// replaced by the value the file supplied.
fn merge_values(base: serde_json::Value, patch: serde_json::Value) -> serde_json::Value {
    match (base, patch) {
        (serde_json::Value::Object(mut base), serde_json::Value::Object(patch)) => {
            for (key, value) in patch {
                let merged = match base.remove(&key) {
                    Some(existing) => merge_values(existing, value),
                    None => value,
                };
                base.insert(key, merged);
            }
            serde_json::Value::Object(base)
        }
        (_, patch) => patch,
    }
}

/// Converts a settings document written by the React/Tauri build into the
/// field names this build uses, so either build can read the other's file.
fn baseline_to_current(value: &serde_json::Value) -> serde_json::Value {
    let Some(source) = value.as_object() else {
        return value.clone();
    };
    let mut out = serde_json::Map::new();
    // Pass through every current-format key first.
    for (key, item) in source {
        out.insert(key.clone(), item.clone());
    }
    let copy = |out: &mut serde_json::Map<String, serde_json::Value>, from: &str, to: &str| {
        if let Some(item) = source.get(from) {
            out.insert(to.to_string(), item.clone());
        }
    };
    copy(&mut out, "bufferFontSize", "fontSize");
    copy(&mut out, "bufferFontFamily", "fontFamily");
    copy(&mut out, "rightClickAction", "rightClick");
    copy(&mut out, "closeConfirmDefault", "confirmClose");
    copy(&mut out, "recordDefault", "defaultRecord");
    copy(&mut out, "terminalBackgroundImage", "backgroundImage");
    copy(&mut out, "terminalBackgroundOpacity", "backgroundOpacity");
    copy(&mut out, "terminalBackgroundFit", "backgroundFit");
    if let Some(panels) = source.get("panels").and_then(|value| value.as_object()) {
        for (from, to) in [
            ("sessions", "showSessionPanel"),
            ("filer", "showFilerPanel"),
            ("sender", "showSenderPanel"),
        ] {
            if let Some(flag) = panels.get(from) {
                out.insert(to.to_string(), flag.clone());
            }
        }
    }
    if let Some(mode) = source.get("gutterMode").and_then(|value| value.as_str()) {
        out.insert(
            "showTimestamps".into(),
            serde_json::Value::Bool(matches!(mode, "both" | "time")),
        );
        out.insert(
            "showLineNumbers".into(),
            serde_json::Value::Bool(matches!(mode, "both" | "line")),
        );
    }
    serde_json::Value::Object(out)
}

impl Settings {
    /// The settings as a file either build can read: the React build's field
    /// names plus the fields only this build has.
    pub fn export_value(&self) -> serde_json::Value {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        if let Some(object) = value.as_object_mut() {
            let set = |object: &mut serde_json::Map<String, serde_json::Value>,
                       key: &str,
                       item: serde_json::Value| {
                object.insert(key.to_string(), item);
            };
            set(object, "bufferFontSize", serde_json::json!(self.font_size));
            set(
                object,
                "bufferFontFamily",
                serde_json::json!(self.font_family.clone().unwrap_or_default()),
            );
            set(
                object,
                "rightClickAction",
                serde_json::json!(self.right_click),
            );
            set(
                object,
                "closeConfirmDefault",
                serde_json::json!(self.confirm_close),
            );
            set(
                object,
                "recordDefault",
                serde_json::json!(self.default_record),
            );
            set(
                object,
                "terminalBackgroundImage",
                serde_json::json!(self.background_image.clone().unwrap_or_default()),
            );
            set(
                object,
                "terminalBackgroundOpacity",
                serde_json::json!(self.background_opacity),
            );
            set(
                object,
                "terminalBackgroundFit",
                serde_json::json!(self.background_fit),
            );
            set(
                object,
                "panels",
                serde_json::json!({
                    "sessions": self.show_session_panel,
                    "filer": self.show_filer_panel,
                    "sender": self.show_sender_panel,
                }),
            );
            let gutter = match (self.show_line_numbers, self.show_timestamps) {
                (true, true) => "both",
                (true, false) => "line",
                (false, true) => "time",
                (false, false) => "off",
            };
            set(object, "gutterMode", serde_json::json!(gutter));
            // Exports record the language in effect, like the baseline build,
            // even though the settings file omits it while following the OS.
            set(object, "uiLanguage", serde_json::json!(self.ui_language()));
        }
        value
    }

    /// Applies an imported file in either field naming scheme.
    pub fn import_value(&mut self, value: &serde_json::Value) {
        let patch = baseline_to_current(value);
        self.merge_import(&patch);
    }

    pub fn path() -> PathBuf {
        store::config_dir().join("gpui-settings.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<Settings>(&raw) {
                Ok(mut loaded) => {
                    // Fill in any shortcuts a new release added.
                    let defaults = ShortcutTable::defaults();
                    for (id, chord) in defaults.bindings {
                        loaded.shortcuts.bindings.entry(id).or_insert(chord);
                    }
                    crate::i18n::init(loaded.i18n_dir.as_deref().map(std::path::Path::new));
                    loaded.normalize();
                    loaded
                }
                Err(err) => {
                    edgeterm_core::logging::record(
                        "WARN",
                        format_args!(
                            "ignoring unreadable GPUI settings at {}: {err}",
                            path.display()
                        ),
                    );
                    Settings::default()
                }
            },
            Err(_) => Settings::default(),
        }
    }

    pub(crate) fn normalize(&mut self) {
        self.font_size = self.font_size.clamp(BUFFER_FONT_MIN, BUFFER_FONT_MAX);
        self.panel_font_size = self.panel_font_size.clamp(PANEL_FONT_MIN, PANEL_FONT_MAX);
        self.line_height = self.line_height.clamp(1.0, 2.0);
        self.terminal_scrollback = self.terminal_scrollback.min(SCROLLBACK_MAX);
        if !matches!(self.background_fit.as_str(), "cover" | "contain" | "repeat") {
            self.background_fit = default_background_fit();
        }
        if self.background_image.as_deref() == Some("") {
            self.background_image = None;
        }
        self.sidebar_width = self.sidebar_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.right_sidebar_width = self.right_sidebar_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.bottom_height = self.bottom_height.clamp(BOTTOM_MIN, BOTTOM_MAX);
        self.background_opacity = self.background_opacity.min(100);
        self.sender_repeat_every = self.sender_repeat_every.clamp(1, 86_400);
        self.sender_repeat_times = self.sender_repeat_times.min(100_000);
        self.panel_docks.normalize();
        if let Some(language) = self.ui_language.as_mut() {
            if language.trim().is_empty() {
                self.ui_language = None;
            } else {
                *language = crate::i18n::normalize_language(language).to_string();
            }
        }
        if self
            .i18n_dir
            .as_deref()
            .is_some_and(|dir| dir.trim().is_empty())
        {
            self.i18n_dir = None;
        }
        if !matches!(
            self.sender_save_level.as_str(),
            "profile" | "group" | "kind" | "global"
        ) {
            self.sender_save_level = default_save_level();
        }
        if !matches!(self.program_clipboard.as_str(), "ask" | "allow" | "deny") {
            self.program_clipboard = default_program_clipboard();
        }
    }

    /// Applies an imported settings file on top of the current values: only
    /// the fields the file names change, everything else is kept.
    pub fn merge_import(&mut self, value: &serde_json::Value) {
        let Ok(current) = serde_json::to_value(&*self) else {
            return;
        };
        let merged = merge_values(current, value.clone());
        if let Ok(next) = serde_json::from_value::<Settings>(merged) {
            *self = next;
            self.normalize();
        }
    }

    /// Queues a settings write on the single settings writer thread. Saving
    /// rewrites and fsyncs the whole file, which must not happen on the UI
    /// thread; serialization stays here because it needs no disk. Call
    /// [`Settings::flush`] before the process exits.
    pub fn save(&self) -> edgeterm_core::error::Result<()> {
        let path = Self::path();
        let text = serde_json::to_string_pretty(self)?;
        match settings_writer().send(SettingsJob::Save(path, text)) {
            Ok(()) => Ok(()),
            Err(mpsc::SendError(SettingsJob::Save(path, text))) => {
                write_settings_file(&path, &text)
            }
            Err(mpsc::SendError(SettingsJob::Flush(_))) => {
                Err(AppError::new("the settings writer stopped"))
            }
        }
    }

    /// Waits until every queued settings write has reached disk.
    pub fn flush() {
        let (done, wait) = mpsc::channel();
        if settings_writer().send(SettingsJob::Flush(done)).is_ok() && wait.recv().is_err() {
            edgeterm_core::log_error!(
                "EdgeTerm: settings writer stopped before the flush completed"
            );
        }
    }

    pub fn ui_language(&self) -> &str {
        match &self.ui_language {
            Some(language) => language.as_str(),
            None => crate::i18n::normalize_language(crate::i18n::detect_system_language()),
        }
    }

    pub fn panel_visible(&self, panel: PanelName) -> bool {
        match panel {
            PanelName::Sessions => self.show_session_panel,
            PanelName::Filer => self.show_filer_panel,
            PanelName::Sender => self.show_sender_panel,
            PanelName::Monitor => self.show_monitor_panel,
        }
    }

    pub fn set_panel_visible(&mut self, panel: PanelName, visible: bool) {
        match panel {
            PanelName::Sessions => self.show_session_panel = visible,
            PanelName::Filer => self.show_filer_panel = visible,
            PanelName::Sender => self.show_sender_panel = visible,
            PanelName::Monitor => self.show_monitor_panel = visible,
        }
    }

    pub fn dock_of(&self, panel: PanelName) -> DockSlot {
        self.panel_docks.dock_of(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_import_only_changes_named_fields() {
        let mut settings = Settings {
            font_size: 18.0,
            theme: ThemeMode::SerialxDark,
            background_image: Some("wall.png".into()),
            ..Settings::default()
        };
        let patch = serde_json::json!({ "fontSize": 22.0, "copyOnSelect": false });
        settings.merge_import(&patch);
        assert_eq!(settings.font_size, 22.0);
        assert!(!settings.copy_on_select);
        // Fields the file never named keep their current values.
        assert_eq!(settings.theme, ThemeMode::SerialxDark);
        assert_eq!(settings.background_image.as_deref(), Some("wall.png"));
    }

    #[test]
    fn nested_import_merges_objects() {
        let mut settings = Settings {
            panel_font_size: 15.0,
            ..Settings::default()
        };
        let patch = serde_json::json!({ "shortcuts": { "find": null } });
        settings.merge_import(&patch);
        assert_eq!(settings.shortcuts.bindings.get("find"), Some(&None));
        assert_eq!(settings.panel_font_size, 15.0);
    }
}
