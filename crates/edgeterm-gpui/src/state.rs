//! UI state for the GPUI front end: workspace, panels, dialogs and actions.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use async_channel::Receiver;
use gpui::{
    App, Bounds, ClipboardItem, Context, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
    Pixels, Subscription, TextSystem, Window, WindowBounds, font, px,
};
use parking_lot::Mutex;

use edgeterm_core::app::AppService;
pub use edgeterm_core::app::runtime;
use edgeterm_core::host::CoreEvent;
use edgeterm_core::model::{
    AuthKind, AuthPrompt, CommandScope, DirListing, FileEntry, HostKeyChange, LineEnding,
    OpenSessionOutcome, SavedCommand, SessionGroup, SessionInfo, SessionKind, SessionProfile,
    Theme as CoreTheme,
};
use edgeterm_core::ssh_config::SshConfigPreview;
use edgeterm_core::store::WindowGeometry;

use crate::ai_tools::is_ai_session_command;
use crate::find::FindOptions;
use crate::history::{CommandHistory, CommandSuggestion};
use crate::i18n::t;
use crate::panel_dock::{DockSlot, PanelDocks, PanelName};
use crate::settings::{
    BOTTOM_MAX, BOTTOM_MIN, BOTTOM_MIN_SENDER, SENDER_COMPACT_H, SIDEBAR_MAX, SIDEBAR_MIN, Settings,
};
use crate::shortcuts::{KeyChord, ShortcutTable, code_from_key};
use crate::terminal::{
    FindHighlight, FindMatch, FindScope, Osc133Marker, ReportedCwd, TerminalView,
    build_find_highlight,
};
use crate::terminal_prompt::is_input_prompt;
use crate::theme::{Theme, ThemeMode};
use crate::transfer::{TransferEvent, TransferNoticeKind};
use crate::updater::UpdateState;

pub type PaneId = String;

pub const MENU_H: f32 = 30.0;
/// Height of a pane's tab strip including its bottom border.
pub const TAB_STRIP_H: f32 = 29.0;
/// Smallest workspace area the dock clamping leaves untouched.
pub const MIN_WORKSPACE_W: f32 = 240.0;
pub const MIN_WORKSPACE_H: f32 = 160.0;

pub use crate::layout::{LayoutNode, SplitDir, SplitSide};

/// Rounds `value` to a whole device pixel the same way GPUI's layout engine
/// does (ties toward zero), then converts back to logical pixels.
pub(crate) fn device_snapped(value: f32, scale_factor: f32) -> f32 {
    let scale_factor = if scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let scaled = value * scale_factor;
    if scaled == 0.0 {
        return 0.0;
    }
    ((scaled.abs() - 0.5).ceil().copysign(scaled)) / scale_factor
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnState {
    Connecting,
    Connected,
    Closed,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommandActivity {
    #[default]
    Idle,
    Running,
    Complete,
}

pub struct SessionUi {
    pub id: String,
    pub profile: SessionProfile,
    pub info: Option<SessionInfo>,
    pub state: ConnState,
    pub message: Option<String>,
    pub term: Option<TerminalView>,
    pub cols: u16,
    pub rows: u16,
    /// Absolute buffer rows (scrollback included); see `Selection`.
    pub selection: Option<crate::terminal::Selection>,
    pub drag_anchor: Option<(usize, u16)>,
    /// Whether the pointer moved after the button went down, so a plain click
    /// does not overwrite the clipboard under copy-on-select.
    pub drag_moved: bool,
    /// Lines above the visible screen, refreshed whenever output arrives.
    pub scrollback_len: usize,
    pub pane_id: PaneId,
    pub ordinal: usize,
    /// Stable tab number shown in the tab strip and chosen by Alt/Cmd+1..9.
    pub number: u32,
    pub last_cwd: Option<String>,
    /// The shell's latest OSC 7 / 1337 / 9 directory report.
    pub reported_cwd: Option<ReportedCwd>,
    /// Whether the running command is an agentic CLI session.
    pub activity_kind_ai: bool,
    pub command_activity: CommandActivity,
    /// When a background command finished, driving the completion particles.
    pub completed_at: Option<std::time::Instant>,
    /// Whether the submitted command is an agentic CLI session.
    pub ai_session: bool,
    /// Whether the CLI has an open turn (a keystroke opened it, quiet ends it).
    pub ai_turn: bool,
    pub ai_last_activity_at: Option<std::time::Instant>,
    /// The line currently typed at the prompt, mirrored from keystrokes so
    /// completion suggestions and history capture need no screen scraping.
    pub input_buffer: String,
    /// Length of the logical line the prompt occupied when typing started, so
    /// the submitted command can be read back out of the buffer.
    pub input_anchor: Option<usize>,
    /// Set when a keystroke edited the line in a way the mirror cannot follow
    /// (tab completion, ^U, ^W, cursor movement); history capture then waits
    /// for the next prompt instead of recording a wrong command.
    pub input_stale: bool,
    pub suggestions: Vec<CommandSuggestion>,
    /// Index of the selected suggestion; -1 while the popup is passive.
    pub suggestion_index: i32,
    pub dismissed_input: String,
    /// The user allowed this session's OSC 52 writes when asked.
    pub program_clipboard_allowed: bool,
    pub osc52: crate::osc52::Osc52Scanner,
    pub xmodem: crate::xmodem::XmodemController,
    pub zmodem: crate::zmodem::ZmodemController,
    /// The latest terminal file-transfer notice and its expiry generation.
    pub transfer_notice: Option<TransferNotice>,
    /// Uncommitted IME composition text shown at the cursor.
    pub ime_preedit: String,
    pub tmux: Option<crate::tmux::TmuxSession>,
}

#[derive(Clone)]
pub struct TransferNotice {
    pub message: String,
    pub kind: TransferNoticeKind,
    pub generation: u64,
}

impl SessionUi {
    pub fn begin_command(&mut self, command: Option<&str>) {
        if self.command_activity == CommandActivity::Running || self.ai_session {
            return;
        }
        self.completed_at = None;
        let ai = command.map(is_ai_session_command).unwrap_or(false);
        if ai {
            // An agentic CLI runs until the user quits it, so the session
            // itself is not a running command; a keystroke opens a turn.
            self.ai_session = true;
            self.ai_turn = false;
            self.ai_last_activity_at = None;
            self.activity_kind_ai = true;
            self.command_activity = CommandActivity::Idle;
            return;
        }
        self.activity_kind_ai = false;
        self.command_activity = CommandActivity::Running;
    }

    /// Marks the running command complete. The active terminal already shows
    /// its returned prompt, so only background tabs keep a highlight.
    pub fn finish_command(&mut self, active: bool) {
        let ai = self.ai_session;
        if ai {
            self.ai_session = false;
            self.ai_turn = false;
            self.activity_kind_ai = true;
            self.command_activity = if active {
                CommandActivity::Idle
            } else {
                CommandActivity::Complete
            };
        } else if self.command_activity == CommandActivity::Running {
            self.command_activity = if active {
                self.activity_kind_ai = false;
                CommandActivity::Idle
            } else {
                CommandActivity::Complete
            };
        }
        self.completed_at =
            (self.command_activity == CommandActivity::Complete).then(std::time::Instant::now);
    }

    pub fn clear_activity(&mut self) {
        self.command_activity = CommandActivity::Idle;
        self.activity_kind_ai = false;
        self.ai_session = false;
        self.ai_turn = false;
        self.completed_at = None;
    }

    /// Shared cleanup when the transport drops or reports an error.
    pub fn connection_ended(&mut self) {
        self.clear_activity();
        self.xmodem.session_ended();
        self.zmodem.session_ended();
        if let Some(tmux) = self.tmux.as_mut() {
            tmux.disconnect();
        }
    }

    pub fn activity_label(&self) -> Option<String> {
        match self.command_activity {
            CommandActivity::Idle => None,
            CommandActivity::Running => Some(if self.activity_kind_ai {
                "AI running".to_string()
            } else {
                "command running".to_string()
            }),
            CommandActivity::Complete => Some(if self.activity_kind_ai {
                "AI finished".to_string()
            } else {
                "command finished".to_string()
            }),
        }
    }

    pub fn title(&self) -> String {
        if self.ordinal == 0 {
            self.profile.name.clone()
        } else {
            format!("{} ({})", self.profile.name, self.ordinal)
        }
    }

    pub fn is_file_session(&self) -> bool {
        matches!(self.profile.kind, SessionKind::Ftp | SessionKind::Sftp)
    }

    /// True while a file transfer owns the session's byte stream.
    pub fn is_transfer_active(&self) -> bool {
        self.xmodem.is_active() || self.zmodem.is_active()
    }

    pub fn supports_remote_files(&self) -> bool {
        self.info
            .as_ref()
            .map(|info| info.supports_remote_files)
            .unwrap_or(false)
            && self.state == ConnState::Connected
    }

    pub fn address(&self) -> String {
        self.info
            .as_ref()
            .map(|info| info.address.clone())
            .unwrap_or_else(|| self.profile.address())
    }

    pub fn protocol_label(&self) -> String {
        self.info
            .as_ref()
            .map(|info| info.protocol.clone())
            .filter(|protocol| !protocol.is_empty())
            .unwrap_or_else(|| kind_label(self.profile.kind).to_string())
    }
}

/// The notice written to a terminal when its connection closes.
fn closed_session_line(language: &str) -> String {
    format!(
        "\r\n{} {}\r\n",
        crate::i18n::t(language, "[session closed]"),
        crate::i18n::t(language, "Press Enter to reconnect.")
    )
}

pub struct Pane {
    pub tabs: Vec<String>,
    pub active_tab: Option<String>,
}

#[derive(Default, Clone)]
pub struct EditableText {
    pub value: String,
    /// Cursor position in Unicode scalar values.
    pub cursor: usize,
}

impl EditableText {
    pub fn new(value: impl Into<String>) -> Self {
        let value = value.into();
        let cursor = value.chars().count();
        Self { value, cursor }
    }

    fn byte_at(&self, char_idx: usize) -> usize {
        self.value
            .char_indices()
            .nth(char_idx)
            .map(|(i, _)| i)
            .unwrap_or(self.value.len())
    }

    pub fn insert(&mut self, text: &str) {
        let text: String = text
            .chars()
            .filter(|c| *c != '\0' && (!c.is_control() || *c == '\n' || *c == '\t'))
            .collect();
        let at = self.byte_at(self.cursor);
        self.value.insert_str(at, &text);
        self.cursor += text.chars().count();
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let start = self.byte_at(self.cursor - 1);
        let end = self.byte_at(self.cursor);
        self.value.replace_range(start..end, "");
        self.cursor -= 1;
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.value.chars().count() {
            return;
        }
        let start = self.byte_at(self.cursor);
        let end = self.byte_at(self.cursor + 1);
        self.value.replace_range(start..end, "");
    }

    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn right(&mut self) {
        let len = self.value.chars().count();
        self.cursor = (self.cursor + 1).min(len);
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.value.chars().count();
    }

    pub fn clear(&mut self) {
        self.value.clear();
        self.cursor = 0;
    }
}

#[derive(Default)]
pub struct FormState {
    pub values: BTreeMap<String, EditableText>,
    pub order: Vec<String>,
    pub active: Option<String>,
}

impl FormState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.values.clear();
        self.order.clear();
        self.active = None;
    }

    pub fn ensure_order(&mut self, key: &str) {
        if !self.order.iter().any(|k| k == key) {
            self.order.push(key.to_string());
        }
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        self.ensure_order(key);
        self.values
            .insert(key.to_string(), EditableText::new(value));
    }

    pub fn get(&self, key: &str) -> &str {
        self.values.get(key).map(|v| v.value.as_str()).unwrap_or("")
    }

    pub fn bool(&self, key: &str) -> bool {
        self.get(key) == "1"
    }

    pub fn set_bool(&mut self, key: &str, value: bool) {
        self.set(key, if value { "1" } else { "0" });
    }

    pub fn toggle(&mut self, key: &str) {
        let current = self.bool(key);
        self.set_bool(key, !current);
    }

    pub fn focus(&mut self, key: &str) {
        self.ensure_order(key);
        self.active = Some(key.to_string());
    }

    pub fn cycle(&mut self, backwards: bool) {
        if self.order.is_empty() {
            return;
        }
        let current = self
            .active
            .as_ref()
            .and_then(|active| self.order.iter().position(|k| k == active));
        let next = match (current, backwards) {
            (Some(i), false) => (i + 1) % self.order.len(),
            (Some(i), true) => (i + self.order.len() - 1) % self.order.len(),
            (None, false) => 0,
            (None, true) => self.order.len() - 1,
        };
        self.active = Some(self.order[next].clone());
    }

    pub fn active_text_mut(&mut self) -> Option<&mut EditableText> {
        let key = self.active.clone()?;
        self.values.get_mut(&key)
    }

    pub fn has_active_text(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|key| self.values.contains_key(key))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SideRef {
    FilerLocal,
    FilerRemote,
    SessionLocal(String),
    SessionRemote(String),
}

#[derive(Clone)]
pub struct FileItem {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
}

#[derive(Clone)]
pub struct InputField {
    pub key: String,
    pub label: String,
    pub secret: bool,
}

#[derive(Clone)]
pub enum InputAction {
    ExportSessionsPath,
    ImportSessionsPath,
    ExportSettingsPath,
    ImportSettingsPath,
    ImportSshConfigPath,
    FilerMkdir(SideRef),
    FilerNewFile(SideRef),
    FilerRename {
        side: SideRef,
        from: String,
    },
    XmodemSend {
        session_id: String,
        block_size: usize,
    },
    XmodemReceive {
        session_id: String,
    },
    ZmodemSendFiles {
        session_id: String,
        respond: async_channel::Sender<Vec<String>>,
    },
    ZmodemOffer {
        session_id: String,
        respond: async_channel::Sender<Option<String>>,
    },
}

/// The numeric rows of the Display Settings dialog that accept a typed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DisplayNumber {
    PanelFont,
    BufferFont,
    Scrollback,
    Opacity,
}

impl DisplayNumber {
    pub fn range(self) -> (f64, f64) {
        match self {
            DisplayNumber::PanelFont => (
                crate::settings::PANEL_FONT_MIN as f64,
                crate::settings::PANEL_FONT_MAX as f64,
            ),
            DisplayNumber::BufferFont => (
                crate::settings::BUFFER_FONT_MIN as f64,
                crate::settings::BUFFER_FONT_MAX as f64,
            ),
            DisplayNumber::Scrollback => (0.0, crate::settings::SCROLLBACK_MAX as f64),
            DisplayNumber::Opacity => (0.0, 100.0),
        }
    }

    pub fn field(self) -> DisplayField {
        match self {
            DisplayNumber::PanelFont => DisplayField::PanelFont,
            DisplayNumber::BufferFont => DisplayField::BufferFont,
            DisplayNumber::Scrollback => DisplayField::Scrollback,
            DisplayNumber::Opacity => DisplayField::Opacity,
        }
    }

    pub fn read(self, draft: &DisplaySettingsDraft) -> String {
        match self {
            DisplayNumber::PanelFont => draft.panel_font_size.to_string(),
            DisplayNumber::BufferFont => draft.buffer_font_size.to_string(),
            DisplayNumber::Scrollback => draft.terminal_scrollback.to_string(),
            DisplayNumber::Opacity => draft.background_opacity.to_string(),
        }
    }

    pub fn write(self, draft: &mut DisplaySettingsDraft, value: f64) {
        let (min, max) = self.range();
        let value = value.clamp(min, max).round();
        match self {
            DisplayNumber::PanelFont => draft.panel_font_size = value as f32,
            DisplayNumber::BufferFont => draft.buffer_font_size = value as f32,
            DisplayNumber::Scrollback => draft.terminal_scrollback = value as u32,
            DisplayNumber::Opacity => draft.background_opacity = value as u8,
        }
    }
}

/// Which Display Settings control currently has an inline text editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DisplayField {
    PanelFont,
    BufferFont,
    Scrollback,
    Opacity,
    PanelFamily,
    BufferFamily,
}

impl DisplayField {
    pub fn as_number(self) -> Option<DisplayNumber> {
        match self {
            DisplayField::PanelFont => Some(DisplayNumber::PanelFont),
            DisplayField::BufferFont => Some(DisplayNumber::BufferFont),
            DisplayField::Scrollback => Some(DisplayNumber::Scrollback),
            DisplayField::Opacity => Some(DisplayNumber::Opacity),
            _ => None,
        }
    }

    pub fn family_panel(self) -> Option<bool> {
        match self {
            DisplayField::PanelFamily => Some(true),
            DisplayField::BufferFamily => Some(false),
            _ => None,
        }
    }
}

/// The text a Display Settings control is being edited with.
#[derive(Clone)]
pub struct DisplayEdit {
    pub field: DisplayField,
    pub text: EditableText,
}

pub type DockSlotBounds = Arc<Mutex<HashMap<(DockSlot, PanelName), Bounds<Pixels>>>>;

/// Editable copy of the Display Settings dialog: nothing takes effect until
/// Apply, Cancel drops every change and Reset restores the defaults.
#[derive(Clone)]
pub struct DisplaySettingsDraft {
    pub panel_font_size: f32,
    pub buffer_font_size: f32,
    pub panel_font_family: String,
    pub buffer_font_family: String,
    pub terminal_scrollback: u32,
    pub cursor_style: String,
    pub cursor_blink: bool,
    pub background_image: String,
    pub background_opacity: u8,
    pub background_fit: String,
    pub error: Option<String>,
    pub system_fonts: Vec<String>,
    /// Copy made by this dialog's picker, removed again if it is cancelled.
    pub picked_image: Option<String>,
}

impl DisplaySettingsDraft {
    pub fn from_settings(settings: &Settings, system_fonts: Vec<String>) -> Self {
        Self {
            panel_font_size: settings.panel_font_size,
            buffer_font_size: settings.font_size,
            panel_font_family: settings.panel_font_family.clone().unwrap_or_default(),
            buffer_font_family: settings.font_family.clone().unwrap_or_default(),
            terminal_scrollback: settings.terminal_scrollback,
            cursor_style: settings.cursor_style.clone(),
            cursor_blink: settings.cursor_blink,
            background_image: settings.background_image.clone().unwrap_or_default(),
            background_opacity: settings.background_opacity,
            background_fit: settings.background_fit.clone(),
            error: None,
            system_fonts,
            picked_image: None,
        }
    }

    pub fn reset_defaults(&mut self) {
        self.panel_font_size = crate::settings::PANEL_FONT_DEFAULT;
        self.buffer_font_size = crate::settings::BUFFER_FONT_DEFAULT;
        self.panel_font_family.clear();
        self.buffer_font_family.clear();
        self.terminal_scrollback = crate::settings::SCROLLBACK_DEFAULT;
        self.cursor_style = "block".into();
        self.cursor_blink = true;
        self.background_image.clear();
        self.background_opacity = crate::settings::BACKGROUND_OPACITY_DEFAULT;
        self.background_fit = "cover".into();
        self.error = None;
    }
}

#[derive(Clone)]
pub struct InputDialog {
    pub title: String,
    pub fields: Vec<InputField>,
    pub action: InputAction,
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct SessionDialogState {
    pub editing_id: Option<String>,
    /// When set, the dialog was opened by a tab's "Save Session…" action
    /// and saving updates that tab's profile in place.
    pub save_tab_id: Option<String>,
    pub kind: SessionKind,
    pub group_id: Option<String>,
    pub color: Option<String>,
    pub show_secrets: bool,
    pub error: Option<String>,
    /// Session created by the dialog's Connect action while its handshake is
    /// still running. The dialog stays open until the handshake succeeds, and
    /// shows the failure message here if it does not.
    pub connecting_tab_id: Option<String>,
}

#[derive(Clone)]

pub enum Dialog {
    Session(SessionDialogState),
    HostKey {
        change: HostKeyChange,
        session_id: String,
    },
    Auth {
        prompt: AuthPrompt,
    },
    ConfirmClose {
        session_ids: Vec<String>,
    },
    ConfirmQuit,
    ConfirmDeleteProfile {
        id: String,
        name: String,
        kind: SessionKind,
        target: String,
        scoped_commands: usize,
    },
    ConfirmDeleteGroup {
        id: String,
        name: String,
        sessions: usize,
        scoped_commands: usize,
    },
    GroupName {
        kind: SessionKind,
        parent_id: Option<String>,
        editing_id: Option<String>,
        error: Option<String>,
    },
    ConfirmDeleteFiles {
        side: SideRef,
        entries: Vec<FileItem>,
    },
    ConfirmReplaceBatch {
        local: SideRef,
        remote: SideRef,
        items: Vec<FileItem>,
        upload: bool,
        message: String,
        ok_label: String,
        /// Where the user asked the batch to land, when it was chosen through
        /// a folder picker rather than the opposite browser pane.
        dest_dir: Option<String>,
    },
    Display,
    Update,
    Shortcuts {
        recording: Option<String>,
        message: Option<String>,
    },
    About,
    PasteWarning {
        session_id: String,
        text: String,
    },
    Input(InputDialog),
    Message {
        title: String,
        body: String,
    },
    ImportSessions {
        data: edgeterm_core::model::AppData,
        path: String,
    },
    SshConfig {
        preview: SshConfigPreview,
        selected: BTreeSet<String>,
    },
    ConfirmClearHistory,
    ConfirmResetSettings,
    /// A settings file waiting for the user to confirm the import.
    ConfirmImportSettings {
        value: serde_json::Value,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MenuId {
    Session,
    Edit,
    Search,
    View,
    Help,
}

#[derive(Clone, Copy, Debug)]
pub enum MenuAction {
    NewSession,
    ImportSshConfig,
    ExportSessions,
    ImportSessions,
    ExportSettings,
    ImportSettings,
    Settings,
    Shortcuts,
    Copy,
    Paste,
    SelectAll,
    ToggleCopyOnSelect,
    TogglePasteWarning,
    ProgramClipboard(&'static str),
    ToggleSuggestions,
    ClearBuffer,
    ClearHistory,
    Find,
    FindNext,
    ToggleSessionsPanel,
    ToggleFilerPanel,
    ToggleSenderPanel,
    ToggleMonitorPanel,
    SplitRight,
    SplitDown,
    RevealCwd,
    Theme(ThemeMode),
    Language(&'static str),
    ToggleQuitConfirm,
    RightClick(&'static str),
    Gutter(GutterMode),
    About,
    Reconnect,
    Disconnect,
    CloseSession,
    PrevTab,
    NextTab,
    PrevPane,
    NextPane,
    ResetPanelLayout,
    MovePanel(PanelName, DockSlot),
    XmodemSend(usize),
    XmodemReceive,
    CancelTransfer,
    Tutorial,
    CheckUpdates,
    RestoreDefaultSettings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GutterMode {
    Both,
    Line,
    Time,
    Off,
}

#[derive(Clone)]
pub enum ContextAction {
    Copy,
    Paste,
    SelectAll,
    ClearBuffer,
    RevealCwd,
    CloseSession,
    CloseTabs(Vec<String>),
    SaveSessionTab(String),
    SplitRight,
    SplitDown,
    DuplicateTab(String),
    SplitTab(String, SplitDir),
    ActivateTab(String),
    SenderEdit(String),
    SenderDelete(String),
    SenderColor(String, Option<String>),
    SenderEnding(String, LineEnding),
    SenderScope(String, CommandScope),
    SenderRepeat(String),
    SenderSaveWithScope(CommandScope),
    SenderSetEnding(LineEnding),
    SenderSetTarget(bool),
    OpenLocalShell,
    ProfileConnect(String),
    ProfileEdit(String),
    ProfileDuplicate(String),
    ProfileDelete(String),
    ProfileMove(String, Option<String>),
    GroupEdit(String),
    GroupDelete(String),
    GroupNewProfile(String),
    GroupNewSubgroup(String),
    KindNewGroup(SessionKind),
    KindImportSshConfig,
    FileOpen(SideRef, FileItem),
    FileRename(SideRef),
    FileDelete(SideRef),
    FileMkdir(SideRef),
    FileNewFile(SideRef),
    FileRefresh(SideRef),
    FileUp(SideRef),
    FileHome(SideRef),
    FileUpload(SideRef),
    FileDownload(SideRef),
    FileToggleSort(SideRef),
    FileSortBy(SideRef, SortKey, bool),
    FileCopyPath(Vec<String>),
    FileCopyName(Vec<String>),
    FileOpenWith(SideRef, FileItem, String),
    FileOpenWithDialog(SideRef, FileItem),
    PanelDock(PanelName, DockSlot),
    PanelHide(PanelName),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ContextMark {
    Radio,
}

#[derive(Clone)]
pub struct ContextItem {
    pub label: String,
    pub shortcut: Option<String>,
    pub disabled: bool,
    pub action: ContextAction,
    pub separator: bool,
    /// A quiet caption over the entries that follow, not an action of its own.
    pub heading: bool,
    pub danger: bool,
    /// SVG asset path for the leading icon.
    pub icon: Option<&'static str>,
    /// `Some(None)` draws an empty swatch ring; `Some(Some(color))` a filled dot.
    pub swatch: Option<Option<u32>>,
    pub checked: Option<bool>,
    pub mark: Option<ContextMark>,
    /// Nested items shown in a fly-out submenu when hovered.
    pub children: Vec<ContextItem>,
    /// Indent level for tree-style choices such as nested groups.
    pub indent: usize,
}

impl ContextItem {
    pub fn blank(action: ContextAction) -> Self {
        Self {
            label: String::new(),
            shortcut: None,
            disabled: false,
            action,
            separator: false,
            heading: false,
            danger: false,
            icon: None,
            swatch: None,
            checked: None,
            mark: None,
            children: Vec::new(),
            indent: 0,
        }
    }

    pub fn separator() -> Self {
        let mut item = Self::blank(ContextAction::Copy);
        item.separator = true;
        item
    }

    pub fn heading(label: impl Into<String>) -> Self {
        let mut item = Self::blank(ContextAction::Copy);
        item.label = label.into();
        item.heading = true;
        item
    }
}

#[derive(Clone)]
pub struct ContextMenu {
    pub x: f32,
    pub y: f32,
    /// `true` when `x` is the menu's right edge (dropdowns off a button).
    pub align_right: bool,
    pub items: Vec<ContextItem>,
}

impl ContextMenu {
    pub fn at(x: f32, y: f32, items: Vec<ContextItem>) -> Self {
        Self {
            x,
            y,
            align_right: false,
            items,
        }
    }
}

/// A program's OSC 52 write waiting for the user's yes.
#[derive(Clone)]
pub struct ClipboardPrompt {
    pub session_id: String,
    pub text: String,
    /// The "always allow" checkbox in the prompt.
    pub always: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FocusKind {
    Terminal,
    Dialog,
    SenderInput,
    SenderName,
    SenderSearch,
    SenderEvery,
    SenderTimes,
    Find,
    SessionFilter,
    FileList(SideRef),
    FilerPath(SideRef),
}

#[derive(Clone)]
pub struct BrowserState {
    pub path: String,
    pub listing: Option<DirListing>,
    pub selected: BTreeSet<String>,
    pub anchor: Option<String>,
    pub error: Option<String>,
    pub loading: bool,
    /// Bumped for every load so a slow listing that finishes after a newer
    /// navigation cannot overwrite the newer result.
    pub load_token: u64,
    pub sort_key: SortKey,
    pub ascending: bool,
}

impl Default for BrowserState {
    fn default() -> Self {
        Self {
            path: String::new(),
            listing: None,
            selected: BTreeSet::new(),
            anchor: None,
            error: None,
            loading: false,
            load_token: 0,
            sort_key: SortKey::Name,
            ascending: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    #[default]
    Name,
    Size,
    Modified,
}

impl BrowserState {
    pub fn set_listing(&mut self, listing: DirListing) {
        self.path = listing.path.clone();
        let names: BTreeSet<String> = listing.entries.iter().map(|e| e.path.clone()).collect();
        self.selected.retain(|p| names.contains(p));
        if self.anchor.as_ref().is_some_and(|a| !names.contains(a)) {
            self.anchor = None;
        }
        self.listing = Some(listing);
        self.error = None;
        self.loading = false;
    }

    pub fn sorted_entries(&self) -> Vec<&FileEntry> {
        let Some(listing) = &self.listing else {
            return Vec::new();
        };
        crate::file_selection::sort_entries(&listing.entries, self.sort_key, self.ascending)
    }

    pub fn selected_items(&self) -> Vec<FileItem> {
        let Some(listing) = &self.listing else {
            return Vec::new();
        };
        listing
            .entries
            .iter()
            .filter(|e| self.selected.contains(&e.path))
            .map(|e| FileItem {
                path: e.path.clone(),
                name: e.name.clone(),
                is_dir: e.is_dir,
                is_symlink: e.is_symlink,
            })
            .collect()
    }

    pub fn display_path(&self) -> &str {
        if self.path.is_empty() {
            "~"
        } else {
            &self.path
        }
    }
}

#[derive(Default)]
pub struct FilerUi {
    pub local: BrowserState,
    pub remote: BrowserState,
    pub remote_session: Option<String>,
    pub show_local: bool,
    /// Bumped each time the Filer is asked to follow a session, so a slow
    /// working-directory lookup cannot overwrite a newer follow.
    pub follow_token: u64,
    /// The session the Filer last followed, so unrelated session events do
    /// not re-run the follow and pull a manually browsed Filer away.
    pub followed_session: Option<String>,
}

pub struct FileWorkspace {
    pub local: BrowserState,
    pub remote: BrowserState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferKindUi {
    Upload,
    Download,
    Delete,
    Copy,
}

#[derive(Clone)]
pub struct TransferUi {
    pub label: String,
    pub session_id: Option<String>,
    pub kind: TransferKindUi,
    pub order: u64,
    pub transferred: u64,
    pub total: u64,
    pub done: bool,
    pub cancelling: bool,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindToggle {
    CaseSensitive,
    WholeWord,
    Regex,
}

pub struct FindUi {
    pub open: bool,
    pub query: EditableText,
    pub applied: String,
    pub options: FindOptions,
    pub in_selection: bool,
    /// Why Find in Selection could not be enabled (currently only "No selection").
    pub notice: Option<&'static str>,
    /// Raw regex syntax error, shown in the status and input hint.
    pub error: Option<String>,
    pub matches: Vec<FindMatch>,
    pub active: i32,
    pub match_count: usize,
    pub highlight: FindHighlight,
    pub scope: Option<FindScope>,
    /// The user's last real selection (Find in Selection can still retrieve it after selecting a match).
    pub replaced: Option<FindScope>,
    /// The selection (absolute coordinates) last set by the find engine, used to detect user changes.
    pub last_find_selection: Option<FindScope>,
    pub select_query: bool,
    pub refresh_pending: bool,
    pub refresh_dirty: bool,
    pub refresh_gen: u64,
}

impl Default for FindUi {
    fn default() -> Self {
        Self {
            open: false,
            query: EditableText::default(),
            applied: String::new(),
            options: FindOptions::default(),
            in_selection: false,
            notice: None,
            error: None,
            matches: Vec::new(),
            active: -1,
            match_count: 0,
            highlight: FindHighlight::default(),
            scope: None,
            replaced: None,
            last_find_selection: None,
            select_query: false,
            refresh_pending: false,
            refresh_dirty: false,
            refresh_gen: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteDragState {
    Downloading,
    Ready,
    Failed,
}

/// A remote file being staged for a system drag. The drag payload resolver
/// waits for the download to finish instead of dropping the drag when a large
/// file is not ready the moment the pointer leaves the window.
pub struct RemoteDragStaging {
    pub path: PathBuf,
    pub transfer_id: String,
    state: Mutex<RemoteDragState>,
    ready: parking_lot::Condvar,
    pub handed: AtomicBool,
}

impl RemoteDragStaging {
    pub fn new(path: PathBuf, transfer_id: String) -> Self {
        Self {
            path,
            transfer_id,
            state: Mutex::new(RemoteDragState::Downloading),
            ready: parking_lot::Condvar::new(),
            handed: AtomicBool::new(false),
        }
    }

    pub fn state(&self) -> RemoteDragState {
        *self.state.lock()
    }

    pub fn finish(&self, ok: bool) {
        *self.state.lock() = if ok {
            RemoteDragState::Ready
        } else {
            RemoteDragState::Failed
        };
        self.ready.notify_all();
    }

    /// Blocks until the staging download settles, then returns the local copy
    /// when it succeeded.
    pub fn wait_ready(&self) -> Option<PathBuf> {
        let mut state = self.state.lock();
        while *state == RemoteDragState::Downloading {
            self.ready.wait(&mut state);
        }
        (*state == RemoteDragState::Ready).then(|| self.path.clone())
    }
}

fn split_field_parts(
    value: &str,
    cursor: usize,
    preedit: Option<&str>,
) -> (String, String, String) {
    let chars: Vec<char> = value.chars().collect();
    let cursor = cursor.min(chars.len());
    let before: String = chars[..cursor].iter().collect();
    let after: String = chars[cursor..].iter().collect();
    let preedit = preedit
        .map(|text| text.replace(['\r', '\n'], " "))
        .unwrap_or_default();
    (before, preedit, after)
}

#[derive(Clone)]
pub struct ScheduleSpec {
    pub text: String,
    pub ending: LineEnding,
    /// `true` resolves the connected sessions at every tick; `false` pins the
    /// session that was active when the schedule started.
    pub target_all: bool,
    pub session_id: Option<String>,
    pub every: u64,
    /// Sends in all; 0 runs until stopped.
    pub times: u32,
}

#[derive(Clone)]
pub struct ScheduleState {
    pub token: u64,
    pub spec: ScheduleSpec,
    pub sent: u32,
    /// When the next tick is due while waiting between sends.
    pub next_at: Option<Instant>,
}

pub struct SenderUi {
    pub input: EditableText,
    pub name: EditableText,
    pub search: EditableText,
    pub ending: LineEnding,
    pub scope: CommandScope,
    pub target_all: bool,
    pub editing_id: Option<String>,
    pub selected_id: Option<String>,
    pub page: usize,
    pub sending: bool,
    pub send_stop: Arc<AtomicBool>,
    pub send_token: u64,
    /// Sessions currently owned by a Sender script or repeat.
    pub busy: HashSet<String>,
    pub schedule: Option<ScheduleState>,
    pub schedule_stop: Option<Arc<AtomicBool>>,
    pub next_schedule_token: u64,
    pub error: Option<String>,
    pub more_open: bool,
    pub more_anchor: (f32, f32),
    pub repeat_open: bool,
    pub repeat_every: EditableText,
    pub repeat_times: EditableText,
    /// Scope picker hanging off Save / Update, at its bottom-right anchor.
    pub save_picker: Option<(f32, f32)>,
    pub save_anchor: (f32, f32),
    /// What the editor held before "Edit" started, restored on cancel.
    pub draft: Option<SenderDraft>,
}

/// A snapshot of the Sender editor, kept so cancelling an edit does not throw
/// away a command the user was writing.
#[derive(Clone)]
pub struct SenderDraft {
    pub input: EditableText,
    pub name: EditableText,
    pub ending: LineEnding,
}

impl Default for SenderUi {
    fn default() -> Self {
        Self {
            input: EditableText::default(),
            name: EditableText::default(),
            search: EditableText::default(),
            ending: LineEnding::Lf,
            scope: CommandScope::Global,
            target_all: false,
            editing_id: None,
            selected_id: None,
            page: 0,
            sending: false,
            send_stop: Arc::new(AtomicBool::new(false)),
            send_token: 0,
            busy: HashSet::new(),
            schedule: None,
            schedule_stop: None,
            next_schedule_token: 1,
            error: None,
            more_open: false,
            more_anchor: (0.0, 0.0),
            repeat_open: false,
            repeat_every: EditableText::new("60"),
            repeat_times: EditableText::new("0"),
            save_picker: None,
            save_anchor: (0.0, 0.0),
            draft: None,
        }
    }
}

/// A divider being dragged between two tmux panes.
#[derive(Clone, Debug)]
pub struct TmuxResizeDrag {
    pub pane: String,
    pub direction: crate::tmux_protocol::TmuxDirection,
    pub start_x: f32,
    pub start_y: f32,
    /// Pixels per cell along the drag axis.
    pub cell: f32,
    /// Whole cells already sent to tmux.
    pub sent: i32,
    pub remainder: f32,
}

#[derive(Clone, Debug)]
pub struct PanelDropTarget {
    pub dock: DockSlot,
    pub before: Option<PanelName>,
    /// Preview rectangle in root coordinates: x, y, width, height.
    pub area: (f32, f32, f32, f32),
    /// Insertion bar in root coordinates: x, y, width, height.
    pub line: Option<(f32, f32, f32, f32)>,
}

#[derive(Clone, Debug)]
pub enum DockDrag {
    PaneSplit {
        path: Vec<usize>,
        index: usize,
        direction: SplitDir,
        start: f32,
        start_sizes: Vec<f32>,
        extent: f32,
    },
    PanelSize {
        dock: DockSlot,
        start: f32,
        start_size: f32,
    },
    PanelSlotSize {
        start: f32,
        start_a: f32,
        start_b: f32,
        total_weight: f32,
        extent: f32,
        a: PanelName,
        b: PanelName,
    },
    PanelMove {
        panel: PanelName,
        start_x: f32,
        start_y: f32,
        active: bool,
        target: Option<PanelDropTarget>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum TabDropZone {
    Strip { index: usize },
    Center,
    Left,
    Right,
    Up,
    Down,
}

impl TabDropZone {
    pub fn split_side(&self) -> Option<SplitSide> {
        match self {
            TabDropZone::Left => Some(SplitSide::Left),
            TabDropZone::Right => Some(SplitSide::Right),
            TabDropZone::Up => Some(SplitSide::Up),
            TabDropZone::Down => Some(SplitSide::Down),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TabDropTarget {
    pub pane_id: PaneId,
    pub zone: TabDropZone,
}

#[derive(Clone, Debug)]
pub struct TabDrag {
    pub tab_id: String,
    pub from_pane: PaneId,
    pub start_x: f32,
    pub start_y: f32,
    pub grab_x: f32,
    pub x: f32,
    pub y: f32,
    pub active: bool,
    pub target: Option<TabDropTarget>,
}

pub struct EdgeTermApp {
    pub service: Arc<AppService>,
    pub settings: Settings,
    pub focus: FocusHandle,
    pub focus_kind: FocusKind,

    pub profiles: Vec<SessionProfile>,
    pub groups: Vec<SessionGroup>,
    pub sender_commands: Vec<SavedCommand>,
    pub serial_ports: Vec<edgeterm_core::model::SerialPortDesc>,

    pub sessions: BTreeMap<String, SessionUi>,
    pub panes: BTreeMap<PaneId, Pane>,
    pub layout: LayoutNode,
    pub active_pane: PaneId,
    /// Explicit expansion state of the Session tree, keyed `kind:<kind>` for
    /// section headings and `group:<id>` for groups. Absent headings start
    /// open and absent groups start closed, matching the React panel.
    pub tree_open: HashMap<String, bool>,
    pub session_filter: EditableText,
    pub next_pane_id: u64,

    pub dialog: Option<Dialog>,
    pub quitting: bool,
    pub dialog_offset: (f32, f32),
    pub dialog_drag: Option<(f32, f32)>,
    pub dialog_attention: bool,
    pub paste_warning_remember: bool,
    pub crash_copied: Option<bool>,
    pub filer_path_edit: Option<(SideRef, EditableText)>,
    pub clipboard_prompt: Option<ClipboardPrompt>,
    pub form: FormState,
    pub shortcuts_draft: Option<ShortcutTable>,
    pub open_menu: Option<MenuId>,
    pub open_submenu: Option<usize>,
    pub context_menu: Option<ContextMenu>,
    pub context_submenu: Option<usize>,
    pub context_submenu_y: f32,

    pub terminal_bounds: Arc<Mutex<HashMap<String, Bounds<Pixels>>>>,
    pub menu_anchors: Arc<Mutex<HashMap<MenuId, Bounds<Pixels>>>>,
    pub tab_strip_bounds: Arc<Mutex<HashMap<PaneId, Bounds<Pixels>>>>,
    /// Where each docked panel was last drawn, so a dock drop can aim at the
    /// real midpoints instead of equal shares of the dock.
    pub dock_slot_bounds: DockSlotBounds,
    pub tab_bounds: Arc<Mutex<HashMap<String, Bounds<Pixels>>>>,
    pub tab_actions_bounds: Arc<Mutex<HashMap<PaneId, Bounds<Pixels>>>>,
    pub tab_view_bounds: Arc<Mutex<HashMap<PaneId, Bounds<Pixels>>>>,
    pub tab_content_bounds: Arc<Mutex<HashMap<PaneId, Bounds<Pixels>>>>,
    pub tab_scroll: HashMap<PaneId, f32>,
    pub tab_edge_scroll_running: bool,
    pub pane_bounds: Arc<Mutex<HashMap<PaneId, Bounds<Pixels>>>>,
    pub window_size: (f32, f32),
    _window_bounds_sub: Option<Subscription>,
    saved_window_geometry: Option<WindowGeometry>,
    window_geometry_gen: u64,
    pub cursor_visible: bool,
    /// Start of the tab activity animation clock.
    pub activity_origin: std::time::Instant,
    /// Horizontal advance of one terminal cell, measured from the buffer font
    /// so mouse mapping matches the rendered text grid.
    pub terminal_cell_w: f32,
    /// The family/size the cell width was measured for, so frames do not
    /// re-run font resolution when nothing changed.
    terminal_cell_key: Option<(Option<String>, String, f32)>,
    /// Device scale factor of the window, used to mirror GPUI's pixel snapping
    /// when mapping pointer coordinates onto terminal rows and columns.
    pub window_scale_factor: f32,
    /// Concrete monospace family used when the settings leave the font unset.
    /// GPUI does not resolve the generic `monospace` name on every platform.
    pub monospace_family: String,
    /// Installed families that draw Nerd Font symbols, used as fallbacks so
    /// prompt glyphs still render when the buffer font lacks them.
    pub symbol_fonts: Vec<String>,

    pub filer: FilerUi,
    pub file_browsers: BTreeMap<String, FileWorkspace>,
    pub transfers: BTreeMap<String, TransferUi>,
    pub transfer_counter: u64,
    pub transfer_events: async_channel::Sender<TransferEvent>,
    pub remote_edits: crate::remote_edit::RemoteEdits,
    /// Remote files already downloaded for an external drag, keyed by path.
    pub remote_drag_staging: Arc<Mutex<HashMap<String, Arc<RemoteDragStaging>>>>,
    /// The terminal scrollbar being dragged and each terminal's track bounds.
    pub terminal_scrollbar_drag: Option<String>,
    pub terminal_scrollbar_bounds: Arc<Mutex<HashMap<String, Bounds<Pixels>>>>,
    /// The tmux pane a selection drag started in, and where each pane drew.
    pub tmux_selecting: Option<String>,
    pub tmux_pane_bounds: Arc<Mutex<HashMap<String, Bounds<Pixels>>>>,
    pub tmux_resize_drag: Option<TmuxResizeDrag>,
    pub tmux_area_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub transfer_notice_counter: u64,
    /// Text currently marked by the input method.
    pub ime_marked: String,

    pub sender: SenderUi,
    pub find: FindUi,
    pub command_history: CommandHistory,
    pub file_type_run: Option<(SideRef, crate::file_selection::TypeRun)>,
    pub display_draft: Option<DisplaySettingsDraft>,
    /// Which display-settings font picker is expanded (`Some(true)` = panel font).
    pub display_font_menu: Option<bool>,
    pub display_edit: Option<DisplayEdit>,
    /// The slider being dragged and every track's last drawn bounds.
    pub display_slider_drag: Option<DisplayNumber>,
    pub display_slider_bounds: Arc<Mutex<HashMap<DisplayField, Bounds<Pixels>>>>,
    pub dialog_scroll: gpui::ScrollHandle,
    pub session_dialog_scroll: gpui::ScrollHandle,
    pub display_dialog_scroll: gpui::ScrollHandle,
    pub background_image_path: Option<String>,
    pub update_state: UpdateState,
    pub update_checking: bool,
    pub toast: Option<String>,
    pub toast_until: Option<Instant>,
    pub selecting: Option<String>,
    /// A mouse button is held and the program receives the events.
    pub mouse_button_down: bool,
    /// X11 button number of the held button (0 left, 1 middle, 2 right).
    pub mouse_button: u8,
    /// Last cell the pointer was over, for motion and release reports.
    pub last_mouse_cell: Option<(u16, u16)>,
    pub drag: Option<DockDrag>,
    pub tab_drag: Option<TabDrag>,
    pub panel_weights: HashMap<PanelName, f32>,
    /// The tmux pane a confirmation dialog is about to close.
    pub pending_tmux_close: Option<(String, String)>,
    /// Resource monitor: latest snapshot and bounded history window.
    pub monitor: crate::monitor::MonitorState,
}

impl EdgeTermApp {
    pub fn new(
        service: Arc<AppService>,
        event_rx: Receiver<CoreEvent>,
        mut settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let viewport = window.viewport_size();
        let window_size = (f32::from(viewport.width), f32::from(viewport.height));
        let window_scale_factor = window.scale_factor();
        let saved_level = settings.sender_save_level.clone();
        let repeat_every = settings.sender_repeat_every;
        let repeat_times = settings.sender_repeat_times;
        let initial_cell_w = (settings.font_size * 0.60).max(4.0);
        let root_pane = "pane-1".to_string();
        let mut panes = BTreeMap::new();
        panes.insert(
            root_pane.clone(),
            Pane {
                tabs: Vec::new(),
                active_tab: None,
            },
        );
        let focus = cx.focus_handle();
        let profiles = service.list_profiles();
        let groups = service.list_session_groups();
        let sender_commands = service.list_sender_commands();
        let serial_ports = service.list_serial_ports().unwrap_or_default();
        let recovery = service.recovery_warnings();
        let monospace_family = service
            .system_monospace_family()
            .unwrap_or_else(|| "monospace".to_string());
        let mut symbol_fonts: Vec<String> = Vec::new();
        for font in service.list_system_fonts() {
            if font.symbols && !symbol_fonts.contains(&font.name) {
                symbol_fonts.push(font.name);
                if symbol_fonts.len() == 2 {
                    break;
                }
            }
        }
        let background_image_path = settings
            .background_image
            .as_deref()
            .and_then(|name| service.background_image_path(name).ok())
            .filter(|path| Path::new(path).is_file());
        // The configured copy can disappear (manual cleanup, moved data
        // directory); drop the dangling reference so settings match reality.
        if settings.background_image.is_some() && background_image_path.is_none() {
            settings.background_image = None;
            if let Err(error) = settings.save() {
                edgeterm_core::log_error!("EdgeTerm: could not save settings: {error}");
            }
        }
        let mut command_history = CommandHistory::new();
        command_history.load(service.list_command_history());
        let (transfer_events, transfer_events_rx) = async_channel::unbounded();
        let (remote_edit_tx, remote_edit_rx) = async_channel::unbounded();
        let remote_edits = crate::remote_edit::RemoteEdits::new(service.clone(), remote_edit_tx);
        let mut app = Self {
            service,
            settings,
            focus: focus.clone(),
            focus_kind: FocusKind::Terminal,
            profiles,
            groups,
            sender_commands,
            serial_ports,
            sessions: BTreeMap::new(),
            panes,
            layout: LayoutNode::leaf(&root_pane),
            active_pane: root_pane,
            tree_open: HashMap::new(),
            session_filter: EditableText::default(),
            next_pane_id: 2,
            dialog: None,
            quitting: false,
            dialog_offset: (0.0, 0.0),
            dialog_drag: None,
            dialog_attention: false,
            paste_warning_remember: false,
            crash_copied: None,
            filer_path_edit: None,
            clipboard_prompt: None,
            form: FormState::new(),
            shortcuts_draft: None,
            open_menu: None,
            open_submenu: None,
            context_menu: None,
            context_submenu: None,
            context_submenu_y: 0.0,
            terminal_bounds: Arc::new(Mutex::new(HashMap::new())),
            menu_anchors: Arc::new(Mutex::new(HashMap::new())),
            tab_strip_bounds: Arc::new(Mutex::new(HashMap::new())),
            dock_slot_bounds: Arc::new(Mutex::new(HashMap::new())),
            tab_bounds: Arc::new(Mutex::new(HashMap::new())),
            tab_actions_bounds: Arc::new(Mutex::new(HashMap::new())),
            tab_view_bounds: Arc::new(Mutex::new(HashMap::new())),
            tab_content_bounds: Arc::new(Mutex::new(HashMap::new())),
            tab_scroll: HashMap::new(),
            tab_edge_scroll_running: false,
            pane_bounds: Arc::new(Mutex::new(HashMap::new())),
            window_size,
            _window_bounds_sub: None,
            saved_window_geometry: None,
            window_geometry_gen: 0,
            cursor_visible: true,
            activity_origin: std::time::Instant::now(),
            terminal_cell_w: initial_cell_w,
            terminal_cell_key: None,
            window_scale_factor,
            monospace_family,
            symbol_fonts,
            filer: FilerUi::default(),
            file_browsers: BTreeMap::new(),
            transfers: BTreeMap::new(),
            transfer_counter: 1,
            transfer_events,
            remote_edits,
            remote_drag_staging: Arc::new(Mutex::new(HashMap::new())),
            terminal_scrollbar_drag: None,
            terminal_scrollbar_bounds: Arc::new(Mutex::new(HashMap::new())),
            tmux_selecting: None,
            tmux_pane_bounds: Arc::new(Mutex::new(HashMap::new())),
            tmux_resize_drag: None,
            tmux_area_bounds: Arc::new(Mutex::new(None)),
            transfer_notice_counter: 1,
            ime_marked: String::new(),
            sender: SenderUi {
                // Start where the last save happened; the level is resolved
                // against the active session the first time the panel is used.
                scope: match saved_level.as_str() {
                    "profile" | "group" | "kind" => CommandScope::Kind {
                        kind: SessionKind::Ssh,
                    },
                    _ => CommandScope::Global,
                },
                repeat_every: EditableText::new(repeat_every.to_string()),
                repeat_times: EditableText::new(repeat_times.to_string()),
                ..SenderUi::default()
            },
            find: FindUi::default(),
            command_history,
            file_type_run: None,
            display_draft: None,
            display_font_menu: None,
            display_edit: None,
            display_slider_drag: None,
            display_slider_bounds: Arc::new(Mutex::new(HashMap::new())),
            dialog_scroll: gpui::ScrollHandle::new(),
            session_dialog_scroll: gpui::ScrollHandle::new(),
            display_dialog_scroll: gpui::ScrollHandle::new(),
            background_image_path,
            update_state: UpdateState::Idle,
            update_checking: false,
            toast: recovery.first().cloned(),
            toast_until: recovery
                .first()
                .map(|_| Instant::now() + Duration::from_secs(4)),
            selecting: None,
            mouse_button_down: false,
            mouse_button: 0,
            last_mouse_cell: None,
            drag: None,
            tab_drag: None,
            panel_weights: HashMap::new(),
            pending_tmux_close: None,
            monitor: crate::monitor::MonitorState::default(),
        };
        app._window_bounds_sub = Some(cx.observe_window_bounds(window, |this, window, cx| {
            this.note_window_geometry(window, cx);
        }));
        app.note_window_geometry(window, cx);
        // Load the local home directory for the Filer.
        let home = app.service.local_home();
        app.load_local_browser(SideRef::FilerLocal, home, cx);
        // Initial sender repeat values.
        app.sender.ending = LineEnding::Lf;
        // Startup preferences mirrored to core (best effort).
        let core_theme = core_theme(app.settings.theme);
        if let Err(error) = app.service.save_startup_theme(core_theme) {
            edgeterm_core::log_error!("EdgeTerm: could not save the startup theme: {error}");
        }
        app.start_event_pump(event_rx, cx);
        app.start_transfer_event_pump(transfer_events_rx, cx);
        app.start_remote_edit_pump(remote_edit_rx, cx);
        app.start_crash_watch(cx);
        app.start_cursor_blink(cx);
        app.start_activity_animation(cx);
        app.start_toast_expiry(cx);
        app.start_monitor_loop(cx);
        app.start_follow_loop(cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |app, cx| app.start_update_check(false, cx));
        })
        .detach();
        app
    }

    pub fn theme(&self) -> Theme {
        Theme::mode(self.settings.theme)
    }

    pub fn lang(&self) -> &str {
        self.settings.ui_language()
    }

    pub fn tr<'a>(&self, key: &'a str) -> &'a str {
        t(self.lang(), key)
    }

    /// Localizes an error or diagnostic message using its structured code
    /// when it came from the core, or its locale key otherwise.
    pub fn error_text(&self, message: &str) -> String {
        crate::i18n::localize_diagnostic_text(self.lang(), message)
    }

    /// Translate `key` and substitute `{name}` placeholders with `args`.
    /// Error parameters are localized through the structured error model.
    pub fn tr_args(&self, key: &str, args: &[(&str, &str)]) -> String {
        let language = self.lang();
        let mut text = t(language, key).to_string();
        for (name, value) in args {
            let value = if *name == "error" {
                crate::i18n::localize_diagnostic_text(language, value)
            } else {
                (*value).to_string()
            };
            text = text.replace(&format!("{{{name}}}"), &value);
        }
        text
    }

    /// Translate `key` and replace each `{}` placeholder with the matching
    /// positional argument.
    pub fn tr_format(&self, key: &str, args: &[&str]) -> String {
        let mut text = self.tr(key).to_string();
        for arg in args {
            text = text.replacen("{}", arg, 1);
        }
        text
    }

    /// Splits a text field around its cursor, inserting the active IME
    /// composition text when the field has focus so it can be drawn inline.
    pub fn field_parts(
        &self,
        value: &str,
        cursor: usize,
        focused: bool,
    ) -> (String, String, String) {
        split_field_parts(value, cursor, focused.then_some(self.ime_marked.as_str()))
    }

    /// Inserts committed input-method text into whichever non-terminal text
    /// field currently has focus. Returns `false` when that focus is not a
    /// text field the IME should feed.
    pub fn ime_commit_focused(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.dialog.is_some() {
            if matches!(self.dialog, Some(Dialog::Display)) && self.display_edit.is_some() {
                self.edit_display_text(&text.replace(['\r', '\n'], " "));
                return true;
            }
            let active_key = self.form.active.clone();
            let numeric = matches!(active_key.as_deref(), Some("baud_rate") | Some("port"));
            let cleaned: String = if numeric {
                text.chars().filter(|ch| ch.is_ascii_digit()).collect()
            } else {
                text.replace(['\r', '\n'], " ")
                    .chars()
                    .filter(|ch| *ch != '\0')
                    .collect()
            };
            if let Some(field) = self.form.active_text_mut()
                && !cleaned.is_empty()
            {
                field.insert(&cleaned);
            }
            return true;
        }
        match self.focus_kind.clone() {
            FocusKind::SenderInput => {
                if self.sender.editing_id.is_none() {
                    self.sender.selected_id = None;
                }
                self.sender.input.insert(text);
                true
            }
            FocusKind::SenderName => {
                let cleaned = crate::sender::clean_sender_name(text);
                if !cleaned.is_empty() && self.sender.name.value.chars().count() < 80 {
                    self.sender.name.insert(&cleaned);
                }
                true
            }
            FocusKind::SenderSearch => {
                self.sender.search.insert(&text.replace(['\r', '\n'], " "));
                true
            }
            FocusKind::SenderEvery => {
                let digits: String = text.chars().filter(|ch| ch.is_ascii_digit()).collect();
                if !digits.is_empty() && self.sender.repeat_every.value.chars().count() < 6 {
                    self.sender.repeat_every.insert(&digits);
                }
                true
            }
            FocusKind::SenderTimes => {
                let digits: String = text.chars().filter(|ch| ch.is_ascii_digit()).collect();
                if !digits.is_empty() && self.sender.repeat_times.value.chars().count() < 6 {
                    self.sender.repeat_times.insert(&digits);
                }
                true
            }
            FocusKind::Find if self.find.open => {
                if self.find.select_query {
                    self.find.query.clear();
                    self.find.select_query = false;
                }
                let single: String = text
                    .chars()
                    .filter(|ch| *ch != '\r' && *ch != '\n' && !ch.is_control())
                    .collect();
                if !single.is_empty() {
                    self.find.query.insert(&single);
                    self.find.notice = None;
                    self.run_find(true, true, cx);
                }
                true
            }
            FocusKind::SessionFilter => {
                self.session_filter.insert(&text.replace(['\r', '\n'], " "));
                true
            }
            FocusKind::FilerPath(_) => {
                if let Some((_, edit)) = self.filer_path_edit.as_mut() {
                    edit.insert(&text.replace(['\r', '\n'], " "));
                }
                true
            }
            _ => false,
        }
    }

    pub fn active_dialog_scroll(&self) -> gpui::ScrollHandle {
        match self.dialog {
            Some(Dialog::Session(_)) => self.session_dialog_scroll.clone(),
            Some(Dialog::Display) => self.display_dialog_scroll.clone(),
            _ => self.dialog_scroll.clone(),
        }
    }

    fn start_event_pump(&self, rx: Receiver<CoreEvent>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            const MAX_BATCH: usize = 256;
            while let Ok(event) = rx.recv().await {
                // Apply everything that is already queued in one UI update so a
                // burst of output does not cause one update/repaint per event.
                let mut batch = Vec::with_capacity(64);
                batch.push(event);
                while batch.len() < MAX_BATCH {
                    match rx.try_recv() {
                        Ok(event) => batch.push(event),
                        Err(_) => break,
                    }
                }
                let ok = this.update(cx, |app, cx| {
                    for event in batch {
                        app.handle_core_event(event, cx);
                    }
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn tab_is_visible(&self, session_id: &str) -> bool {
        self.sessions
            .get(session_id)
            .and_then(|session| self.panes.get(&session.pane_id))
            .is_some_and(|pane| pane.active_tab.as_deref() == Some(session_id))
    }

    fn has_tab_animation(&self) -> bool {
        let now = std::time::Instant::now();
        self.sessions.values().any(|session| {
            if self.tab_is_visible(&session.id) {
                return false;
            }
            match session.command_activity {
                CommandActivity::Running => true,
                CommandActivity::Complete => session
                    .completed_at
                    .is_some_and(|started| now.duration_since(started).as_millis() < 900),
                CommandActivity::Idle => false,
            }
        })
    }

    fn start_activity_animation(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut was_animating = false;
            loop {
                let mut animate = false;
                let ok = this.update(cx, |app, cx| {
                    animate = app.has_tab_animation();
                    if animate || was_animating {
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
                was_animating = animate;
                let interval = if animate { 33 } else { 100 };
                cx.background_executor()
                    .timer(Duration::from_millis(interval))
                    .await;
            }
        })
        .detach();
    }

    fn has_cursor_to_blink(&self) -> bool {
        self.panes.values().any(|pane| {
            pane.active_tab
                .as_deref()
                .and_then(|id| self.sessions.get(id))
                .is_some_and(|session| session.term.is_some())
        })
    }

    fn start_cursor_blink(&self, cx: &mut Context<Self>) {
        if !self.settings.cursor_blink {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let ok = this.update(cx, |app, cx| {
                    if !app.settings.cursor_blink {
                        return;
                    }
                    // Do not repaint an empty window just to toggle a cursor
                    // that is not on screen.
                    if app.has_cursor_to_blink() {
                        app.cursor_visible = !app.cursor_visible;
                        cx.notify();
                    } else if !app.cursor_visible {
                        app.cursor_visible = true;
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The monitor target the active session window implies: an SSH or
    /// SFTP-over-SSH tab samples its remote host, everything else this one.
    pub fn monitor_target_for_active(&self) -> crate::monitor::MonitorTarget {
        let Some(session) = self.active_session() else {
            return crate::monitor::MonitorTarget::Local;
        };
        if session.state != ConnState::Connected {
            return crate::monitor::MonitorTarget::Local;
        }
        match session.profile.kind {
            SessionKind::Ssh | SessionKind::Sftp => {
                crate::monitor::MonitorTarget::Session(session.id.clone())
            }
            _ => crate::monitor::MonitorTarget::Local,
        }
    }

    pub fn sync_monitor_target(&mut self, cx: &mut Context<Self>) {
        let target = self.monitor_target_for_active();
        if self.monitor.set_target(target) {
            cx.notify();
        }
    }

    pub fn monitor_target_label(&self) -> String {
        match &self.monitor.target {
            crate::monitor::MonitorTarget::Local => self.tr("Local System").to_string(),
            crate::monitor::MonitorTarget::Session(id) => self
                .sessions
                .get(id)
                .map(|session| {
                    format!(
                        "{} · {}",
                        session.profile.protocol().to_uppercase(),
                        session.title()
                    )
                })
                .unwrap_or_else(|| "Remote".into()),
        }
    }

    /// Periodically samples the host of the active session while the Monitor
    /// panel is visible, switching targets as soon as the active tab changes.
    fn start_monitor_loop(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut last_target: Option<crate::monitor::MonitorTarget> = None;
            let mut last_at = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let work = match this.update(cx, |app, cx| {
                    if !app.settings.panel_visible(PanelName::Monitor) {
                        return None;
                    }
                    let target = app.monitor_target_for_active();
                    if app.monitor.set_target(target.clone()) {
                        cx.notify();
                    }
                    let changed = last_target.as_ref() != Some(&target);
                    if !changed && last_at.elapsed() < Duration::from_millis(2000) {
                        return None;
                    }
                    last_target = Some(target.clone());
                    last_at = Instant::now();
                    Some((target, app.monitor.collector_handle(), app.service.clone()))
                }) {
                    Ok(work) => work,
                    Err(_) => break,
                };
                let Some((target, collector, service)) = work else {
                    continue;
                };
                match target.clone() {
                    crate::monitor::MonitorTarget::Local => {
                        // sysinfo enumerates disks and network interfaces; run the
                        // refresh off the UI thread so a slow device cannot stall it.
                        let handle = runtime().spawn_blocking(move || {
                            let mut guard =
                                collector.lock().expect("monitor collector lock poisoned");
                            guard
                                .get_or_insert_with(crate::monitor::LocalStatsCollector::new)
                                .refresh()
                        });
                        if let Ok(snapshot) = handle.await {
                            let ok = this.update(cx, |app, cx| {
                                app.monitor.apply_for(&target, snapshot);
                                cx.notify();
                            });
                            if ok.is_err() {
                                break;
                            }
                        }
                    }
                    crate::monitor::MonitorTarget::Session(id) => {
                        let handle = runtime().spawn(async move {
                            service
                                .session_exec(&id, crate::monitor::remote::REMOTE_STATS_SCRIPT)
                                .await
                        });
                        let result = match handle.await {
                            Ok(result) => result.map_err(|error| error.to_string()),
                            Err(error) => Err(format!("monitor task failed: {error}")),
                        };
                        let ok = this.update(cx, |app, cx| {
                            match result {
                                Ok(stdout) => {
                                    match crate::monitor::remote::parse_remote_stats(&stdout) {
                                        Ok(snapshot) => app.monitor.apply_for(&target, snapshot),
                                        Err(error) => app.monitor.set_error(&target, error),
                                    }
                                }
                                Err(error) => app.monitor.set_error(&target, error),
                            }
                            cx.notify();
                        });
                        if ok.is_err() {
                            break;
                        }
                    }
                }
            }
        })
        .detach();
    }

    // --- data refresh -------------------------------------------------------

    pub fn refresh_profiles(&mut self) {
        self.profiles = self.service.list_profiles();
        self.groups = self.service.list_session_groups();
    }

    pub fn refresh_sender_commands(&mut self) {
        self.sender_commands = self.service.list_sender_commands();
        // Importing or syncing can remove the command being edited; leave
        // that stale edit and restore whatever was in the composer before.
        if let Some(id) = self.sender.editing_id.clone()
            && !self.sender_commands.iter().any(|command| command.id == id)
        {
            self.sender.editing_id = None;
            self.sender.error = None;
            if let Some(draft) = self.sender.draft.take() {
                self.sender.input = draft.input;
                self.sender.name = draft.name;
                self.sender.ending = draft.ending;
            } else {
                self.sender.name.clear();
            }
        }
    }

    pub fn toast(&mut self, message: impl Into<String>) {
        let message = message.into();
        let language = self.lang();
        self.toast = Some(crate::i18n::localize_diagnostic_text(language, &message));
        self.toast_until = Some(Instant::now() + Duration::from_secs(4));
    }

    fn start_toast_expiry(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |app, _| {
                        app.toast_until
                            .map(|until| until.saturating_duration_since(Instant::now()))
                            .unwrap_or(Duration::from_millis(1000))
                    })
                    .unwrap_or(Duration::from_millis(1000));
                let wait = if wait.is_zero() {
                    Duration::from_millis(1)
                } else {
                    wait
                };
                cx.background_executor().timer(wait).await;
                let ok = this.update(cx, |app, cx| {
                    let Some(until) = app.toast_until else {
                        return;
                    };
                    if app.toast.is_some() && Instant::now() >= until {
                        app.toast = None;
                        app.toast_until = None;
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    // --- workspace helpers --------------------------------------------------

    /// The active tab id without allocating, for comparisons and lookups.
    pub fn active_session_id_ref(&self) -> Option<&str> {
        self.panes
            .get(&self.active_pane)
            .and_then(|pane| pane.active_tab.as_deref())
    }

    pub fn active_session_id(&self) -> Option<String> {
        self.active_session_id_ref().map(str::to_owned)
    }

    pub fn active_session(&self) -> Option<&SessionUi> {
        let id = self.active_session_id_ref()?;
        self.sessions.get(id)
    }

    pub fn active_session_mut(&mut self) -> Option<&mut SessionUi> {
        let id = self.panes.get(&self.active_pane)?.active_tab.as_deref()?;
        self.sessions.get_mut(id)
    }

    /// The reason the Filer cannot show the active session's remote files,
    /// when that session expects remote browsing but is not connected.
    pub fn filer_offline_reason(&self) -> Option<String> {
        let session = self.active_session()?;
        let declares_remote = session
            .info
            .as_ref()
            .map(|info| info.supports_remote_files)
            .unwrap_or(false);
        if session.profile.kind != SessionKind::Ssh || session.is_file_session() || !declares_remote
        {
            return None;
        }
        match session.state {
            ConnState::Connected => None,
            ConnState::Connecting => Some(self.tr("Connecting…").to_string()),
            _ => Some(
                self.tr("Session disconnected — reconnect to browse and upload files")
                    .to_string(),
            ),
        }
    }

    pub fn active_is_file_session(&self) -> bool {
        self.active_session()
            .map(|session| session.is_file_session())
            .unwrap_or(false)
    }

    pub fn new_pane(&mut self) -> PaneId {
        let id = format!("pane-{}", self.next_pane_id);
        self.next_pane_id += 1;
        self.panes.insert(
            id.clone(),
            Pane {
                tabs: Vec::new(),
                active_tab: None,
            },
        );
        id
    }

    pub fn activate_tab(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let Some(pane_id) = self
            .sessions
            .get(session_id)
            .map(|session| session.pane_id.clone())
        else {
            return;
        };
        self.active_pane = pane_id.clone();
        if let Some(pane) = self.panes.get_mut(&pane_id)
            && pane.tabs.iter().any(|id| id == session_id)
        {
            pane.active_tab = Some(session_id.to_string());
        }
        if let Some(session) = self.sessions.get_mut(session_id)
            && session.command_activity == CommandActivity::Complete
        {
            session.clear_activity();
        }
        if self.find.open {
            self.reset_find_search();
            self.focus_kind = FocusKind::Find;
        } else {
            self.focus_kind = FocusKind::Terminal;
        }
        self.reveal_tab(&pane_id, session_id, cx);
        self.on_active_session_changed(cx);
    }

    pub fn on_active_session_changed(&mut self, cx: &mut Context<Self>) {
        // Both panels follow the active session window: the Filer switches to
        // that session's files and working directory, the resource monitor
        // switches to that session's host. Background state events must not
        // re-run the Filer follow and yank a manually browsed listing.
        let should_follow = match self.active_session() {
            None => {
                if self.filer.remote_session.take().is_some() {
                    self.filer.remote = BrowserState::default();
                }
                self.filer.show_local = true;
                self.filer.followed_session = None;
                false
            }
            Some(session) => {
                let remote = session.profile.kind == SessionKind::Ssh
                    && session.state == ConnState::Connected
                    && session.profile.auto_sftp_enabled()
                    && session.supports_remote_files();
                let id_changed =
                    self.filer.followed_session.as_deref() != Some(session.id.as_str());
                let target_stale = if remote {
                    self.filer.remote_session.as_deref() != Some(session.id.as_str())
                        || self.filer.show_local
                } else if session.profile.kind == SessionKind::Local
                    && session.state == ConnState::Connected
                {
                    self.filer.remote_session.is_some() || !self.filer.show_local
                } else {
                    self.filer.remote_session.is_some() || !self.filer.show_local
                };
                id_changed || target_stale
            }
        };
        if should_follow {
            self.follow_active_session(cx);
        }
        self.sync_monitor_target(cx);
        cx.notify();
    }

    pub fn request_new_session(&mut self, cx: &mut Context<Self>) {
        self.open_session_dialog(None, SessionKind::Ssh, None, cx);
    }

    pub fn open_quick_local_shell(&mut self, cx: &mut Context<Self>) {
        let mut profile = default_profile(SessionKind::Local, None);
        profile.name = self.tr("Local Shell").to_string();
        self.open_profile_in_active_pane(profile, cx);
    }

    pub fn open_profile_in_active_pane(&mut self, profile: SessionProfile, cx: &mut Context<Self>) {
        let pane_id = self.active_pane.clone();
        self.open_profile_in_pane(profile, &pane_id, cx);
    }

    pub fn open_profile_in_pane(
        &mut self,
        profile: SessionProfile,
        pane_id: &PaneId,
        cx: &mut Context<Self>,
    ) {
        let session_id = uuid::Uuid::new_v4().to_string();
        let (cols, rows) = self.terminal_grid(pane_id);
        let number = {
            let used: std::collections::BTreeSet<u32> =
                self.sessions.values().map(|s| s.number).collect();
            let mut candidate = 1u32;
            while used.contains(&candidate) {
                candidate += 1;
            }
            candidate
        };
        let ordinal = self
            .sessions
            .values()
            .filter(|s| {
                (!profile.id.is_empty() && s.profile.id == profile.id)
                    || (profile.id.is_empty() && s.profile.name == profile.name)
            })
            .count();
        let term = if matches!(profile.kind, SessionKind::Ftp | SessionKind::Sftp) {
            None
        } else {
            Some(TerminalView::new(
                cols,
                rows,
                profile
                    .encoding
                    .as_deref()
                    .or(self.settings.default_encoding.as_deref()),
                self.settings.terminal_scrollback as usize,
            ))
        };
        let is_file = matches!(profile.kind, SessionKind::Ftp | SessionKind::Sftp);
        let (tmux_tx, tmux_rx) = async_channel::unbounded();
        let tmux = if is_file {
            None
        } else {
            Some(crate::tmux::TmuxSession::new(
                session_id.clone(),
                self.service.clone(),
                profile
                    .encoding
                    .clone()
                    .or_else(|| self.settings.default_encoding.clone()),
                self.settings.terminal_scrollback as usize,
                tmux_tx,
                self.lang(),
            ))
        };
        self.sessions.insert(
            session_id.clone(),
            SessionUi {
                id: session_id.clone(),
                profile: profile.clone(),
                info: None,
                state: ConnState::Connecting,
                message: None,
                term,
                cols,
                rows,
                selection: None,
                drag_anchor: None,
                drag_moved: false,
                scrollback_len: 0,
                pane_id: pane_id.clone(),
                ordinal,
                number,
                last_cwd: None,
                reported_cwd: None,
                activity_kind_ai: false,
                command_activity: CommandActivity::Idle,
                completed_at: None,
                ai_session: false,
                ai_turn: false,
                ai_last_activity_at: None,
                input_buffer: String::new(),
                input_anchor: None,
                input_stale: false,
                suggestions: Vec::new(),
                suggestion_index: -1,
                dismissed_input: String::new(),
                program_clipboard_allowed: false,
                osc52: crate::osc52::Osc52Scanner::default(),
                xmodem: crate::xmodem::XmodemController::new(
                    self.service.clone(),
                    session_id.clone(),
                    self.transfer_events.clone(),
                    self.lang(),
                ),
                zmodem: crate::zmodem::ZmodemController::new(
                    self.service.clone(),
                    session_id.clone(),
                    self.transfer_events.clone(),
                    self.lang(),
                ),
                transfer_notice: None,
                ime_preedit: String::new(),
                tmux,
            },
        );
        let tmux_session_id = session_id.clone();
        cx.spawn(async move |this, cx| {
            while let Ok(event) = tmux_rx.recv().await {
                let result = this.update(cx, |app, cx| {
                    let removed_panes = {
                        let Some(session) = app.sessions.get_mut(&tmux_session_id) else {
                            return false;
                        };
                        let Some(tmux) = session.tmux.as_mut() else {
                            return false;
                        };
                        tmux.handle_event(event);
                        tmux.take_removed_panes()
                    };
                    if !removed_panes.is_empty() {
                        let mut bounds = app.tmux_pane_bounds.lock();
                        for pane in removed_panes {
                            bounds.remove(&pane);
                        }
                    }
                    cx.notify();
                    true
                });
                if result.is_err() {
                    break;
                }
            }
        })
        .detach();
        if let Some(pane) = self.panes.get_mut(pane_id) {
            pane.tabs.push(session_id.clone());
            pane.active_tab = Some(session_id.clone());
        }
        self.active_pane = pane_id.clone();
        self.focus_kind = FocusKind::Terminal;
        if is_file {
            self.ensure_file_workspace(&session_id, cx);
        }
        self.on_active_session_changed(cx);
        let reveal_id = session_id.clone();
        self.spawn_open_session(session_id, profile, None, cx);
        self.refresh_terminal_sizes(cx);
        self.reveal_tab(pane_id, &reveal_id, cx);
    }

    fn spawn_open_session(
        &mut self,
        session_id: String,
        profile: SessionProfile,
        reuse: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let service = self.service.clone();
        let (cols, rows) = self
            .sessions
            .get(&session_id)
            .map(|s| (s.cols, s.rows))
            .unwrap_or((80, 24));
        let sid = session_id.clone();
        let handle = runtime().spawn(async move {
            service
                .open_session(profile.clone(), sid, reuse, cols, rows)
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(Ok(OpenSessionOutcome::Connected { info })) => {
                        if let Some(session) = app.sessions.get_mut(&session_id) {
                            let is_ssh = session.profile.kind == SessionKind::Ssh;
                            session.info = Some(info);
                            session.state = ConnState::Connected;
                            session.message = None;
                            if is_ssh
                                && session.profile.auto_sftp_enabled()
                                && session.supports_remote_files()
                            {
                                app.on_active_session_changed(cx);
                            }
                        }
                        if app
                            .sessions
                            .get(&session_id)
                            .map(|s| s.is_file_session())
                            .unwrap_or(false)
                        {
                            app.ensure_file_workspace(&session_id, cx);
                            app.load_file_workspace_remote(&session_id, None, cx);
                        }
                        app.session_dialog_connect_succeeded(&session_id, cx);
                        app.refresh_terminal_sizes(cx);
                    }
                    Ok(Ok(OpenSessionOutcome::HostKeyChanged { change })) => {
                        app.dialog = Some(Dialog::HostKey {
                            change,
                            session_id: session_id.clone(),
                        });
                        app.focus_kind = FocusKind::Dialog;
                    }
                    Ok(Err(error)) => {
                        app.session_failed(&session_id, error.to_string(), cx);
                    }
                    Err(join_err) => {
                        let message = app.tr_args(
                            "connection task failed: {join_err}",
                            &[("join_err", &join_err.to_string())],
                        );
                        app.session_failed(&session_id, message, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn session_failed(&mut self, session_id: &str, message: String, cx: &mut Context<Self>) {
        let original = message;
        let message = self.error_text(&original);
        let failed_line = self.tr_args(
            "[connection failed: {message}]",
            &[("message", message.as_str())],
        );
        let cancelled_message = t(self.lang(), "Connection cancelled").to_string();
        let cancelled_line = format!("\r\n{}\r\n", self.tr("[connection cancelled]"));
        if let Some(session) = self.sessions.get_mut(session_id) {
            if original.to_ascii_lowercase().contains("cancel") {
                // Cancelled auth / connect: show as closed unless it was
                // explicitly removed by the user.
                if session.state == ConnState::Connecting {
                    session.state = ConnState::Closed;
                    session.message = Some(cancelled_message.clone());
                    if let Some(term) = session.term.as_mut() {
                        term.process(cancelled_line.as_bytes());
                    }
                }
            } else {
                session.state = ConnState::Error;
                session.message = Some(message.clone());
                if let Some(term) = session.term.as_mut() {
                    term.process(format!("\r\n{failed_line}\r\n").as_bytes());
                }
            }
        }
        let shown_in_dialog = self.session_dialog_connect_failed(session_id, &message, cx);
        if !shown_in_dialog {
            self.toast(message);
        }
    }

    fn remove_pane_state(&mut self, pane_id: &str) {
        self.tab_strip_bounds.lock().remove(pane_id);
        self.tab_actions_bounds.lock().remove(pane_id);
        self.tab_view_bounds.lock().remove(pane_id);
        self.tab_content_bounds.lock().remove(pane_id);
        self.pane_bounds.lock().remove(pane_id);
        self.tab_scroll.remove(pane_id);
    }

    pub fn close_session_now(&mut self, session_id: &str, cx: &mut Context<Self>) {
        // An unloading file workspace must not leave its transfers running.
        let active_transfers: Vec<String> = self
            .transfers
            .iter()
            .filter(|(_, transfer)| {
                transfer.session_id.as_deref() == Some(session_id) && !transfer.done
            })
            .map(|(id, _)| id.clone())
            .collect();
        for transfer_id in active_transfers {
            self.cancel_transfer(&transfer_id, cx);
        }
        if let Err(error) = self.service.close_session(session_id, false) {
            self.toast(self.tr_args(
                "Could not close session: {error}",
                &[("error", &error.to_string())],
            ));
        }
        let Some(mut session) = self.sessions.remove(session_id) else {
            return;
        };
        if let Some(tmux) = session.tmux.as_ref() {
            let mut bounds = self.tmux_pane_bounds.lock();
            for pane_id in tmux.panes.keys() {
                bounds.remove(pane_id);
            }
        }
        if let Some(tmux) = session.tmux.as_mut() {
            tmux.dispose();
        }
        session.xmodem.dispose();
        session.zmodem.dispose();
        self.file_browsers.remove(session_id);
        self.monitor.forget(&crate::monitor::MonitorTarget::Session(
            session_id.to_string(),
        ));
        self.remote_edits.stop_session(session_id);
        self.terminal_bounds.lock().remove(session_id);
        self.terminal_scrollbar_bounds.lock().remove(session_id);
        self.tab_bounds.lock().remove(session_id);
        let pane_id = session.pane_id.clone();
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            pane.tabs.retain(|id| id != session_id);
            if pane.active_tab.as_deref() == Some(session_id) {
                pane.active_tab = pane.tabs.last().cloned();
            }
        }
        let empty = self
            .panes
            .get(&pane_id)
            .map(|p| p.tabs.is_empty())
            .unwrap_or(true);
        let pane_count = self.layout.pane_ids().len();
        if empty && pane_count > 1 {
            if let Some(tree) = self.layout.clone().remove_pane(&pane_id) {
                self.layout = tree;
            }
            self.panes.remove(&pane_id);
            self.remove_pane_state(&pane_id);
            if self.active_pane == pane_id
                && let Some(next) = self.layout.pane_ids().first().cloned()
            {
                self.active_pane = next;
            }
        }
        // Make sure the root always has a pane.
        if self.layout.pane_ids().is_empty() {
            let id = self.new_pane();
            self.layout = LayoutNode::leaf(&id);
            self.active_pane = id;
        }
        if !self.panes.contains_key(&self.active_pane)
            && let Some(next) = self.layout.pane_ids().first().cloned()
        {
            self.active_pane = next;
        }
        self.on_active_session_changed(cx);
        self.refresh_terminal_sizes(cx);
        if let Some(active) = self
            .panes
            .get(&pane_id)
            .and_then(|pane| pane.active_tab.clone())
        {
            self.reveal_tab(&pane_id, &active, cx);
        }
        cx.notify();
    }

    pub fn request_close_session(&mut self, session_id: &str, cx: &mut Context<Self>) {
        self.request_close_tabs(&[session_id.to_string()], cx);
    }

    /// Requests closing one or more tabs. Ended tabs and profiles that opted
    /// out of confirmation close immediately; all other live tabs wait for
    /// one combined confirmation dialog.
    pub fn request_close_tabs(&mut self, ids: &[String], cx: &mut Context<Self>) {
        let mut ask = Vec::new();
        for id in ids {
            let Some(session) = self.sessions.get(id) else {
                continue;
            };
            let ended = matches!(session.state, ConnState::Closed | ConnState::Error);
            let confirm = session
                .profile
                .confirm_close
                .unwrap_or(self.settings.confirm_close);
            if ended || !confirm {
                self.close_session_now(id, cx);
            } else {
                ask.push(id.clone());
            }
        }
        if !ask.is_empty() {
            self.dialog = Some(Dialog::ConfirmClose { session_ids: ask });
            self.focus_kind = FocusKind::Dialog;
            cx.notify();
        }
    }

    pub fn reconnect_session(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get(session_id) else {
            return;
        };
        let profile = session.profile.clone();
        let cols = session.cols;
        let rows = session.rows;
        if let Err(error) = self.service.close_session(session_id, true) {
            self.toast(self.tr_args(
                "Could not close session: {error}",
                &[("error", &error.to_string())],
            ));
        }
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.state = ConnState::Connecting;
            session.message = None;
            session.selection = None;
            session.drag_anchor = None;
            session.scrollback_len = 0;
            session.info = None;
            session.xmodem.session_ended();
            session.zmodem.session_ended();
            if !session.is_file_session() {
                session.term = Some(TerminalView::new(
                    cols,
                    rows,
                    profile
                        .encoding
                        .as_deref()
                        .or(self.settings.default_encoding.as_deref()),
                    self.settings.terminal_scrollback as usize,
                ));
            }
        }
        if self
            .sessions
            .get(session_id)
            .map(|s| s.is_file_session())
            .unwrap_or(false)
        {
            self.file_browsers.remove(session_id);
            self.ensure_file_workspace(session_id, cx);
        }
        self.spawn_open_session(session_id.to_string(), profile, None, cx);
        self.focus_kind = FocusKind::Terminal;
        cx.notify();
    }

    pub fn disconnect_session(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.service.close_session(session_id, false) {
            self.toast(self.tr_args(
                "Could not close session: {error}",
                &[("error", &error.to_string())],
            ));
        }
        let disconnected_message = t(self.lang(), "Disconnected").to_string();
        let closed_line = closed_session_line(self.lang());
        if let Some(session) = self.sessions.get_mut(session_id)
            && session.state == ConnState::Connected
        {
            session.state = ConnState::Closed;
            session.message = Some(disconnected_message);
            session.xmodem.session_ended();
            session.zmodem.session_ended();
            if let Some(term) = session.term.as_mut() {
                term.process(closed_line.as_bytes());
            }
        }
        self.toast("Session disconnected");
        cx.notify();
    }

    pub fn toggle_session_connection(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let state = self.sessions.get(session_id).map(|s| s.state);
        match state {
            Some(ConnState::Connected) => self.disconnect_session(session_id, cx),
            Some(ConnState::Closed) | Some(ConnState::Error) => {
                self.reconnect_session(session_id, cx)
            }
            _ => {}
        }
    }

    pub fn split_active(&mut self, direction: SplitDir, cx: &mut Context<Self>) {
        let side = match direction {
            SplitDir::Row => SplitSide::Right,
            SplitDir::Column => SplitSide::Down,
        };
        self.split_active_side(side, cx);
    }

    pub fn split_active_side(&mut self, side: SplitSide, cx: &mut Context<Self>) {
        let Some(profile) = self.active_session().map(|session| session.profile.clone()) else {
            return;
        };
        let new_pane = self.new_pane();
        let current_pane = self.active_pane.clone();
        self.layout = self
            .layout
            .clone()
            .split_pane(&current_pane, side, &new_pane);
        self.active_pane = new_pane.clone();
        self.refresh_terminal_sizes(cx);
        self.open_profile_in_pane(profile, &new_pane, cx);
    }

    /// Duplicates the given tab inside its own pane.
    pub fn duplicate_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get(id) else {
            return;
        };
        let profile = session.profile.clone();
        let pane_id = session.pane_id.clone();
        self.open_profile_in_pane(profile, &pane_id, cx);
    }

    /// Splits the pane holding `id` and opens the same profile in the new one.
    pub fn split_tab(&mut self, id: &str, direction: SplitDir, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get(id) else {
            return;
        };
        let profile = session.profile.clone();
        let pane_id = session.pane_id.clone();
        let side = match direction {
            SplitDir::Row => SplitSide::Right,
            SplitDir::Column => SplitSide::Down,
        };
        let new_pane = self.new_pane();
        self.layout = self.layout.clone().split_pane(&pane_id, side, &new_pane);
        self.active_pane = new_pane.clone();
        self.refresh_terminal_sizes(cx);
        self.open_profile_in_pane(profile, &new_pane, cx);
    }

    /// Moves a tab within its current pane to `index` among the other tabs.
    pub fn move_tab(&mut self, tab_id: &str, index: usize, cx: &mut Context<Self>) {
        let Some(pane_id) = self
            .sessions
            .get(tab_id)
            .map(|session| session.pane_id.clone())
        else {
            return;
        };
        let Some(pane) = self.panes.get_mut(&pane_id) else {
            return;
        };
        let Some(from) = pane.tabs.iter().position(|id| id == tab_id) else {
            return;
        };
        let mut tabs = pane.tabs.clone();
        tabs.remove(from);
        let to = index.min(tabs.len());
        if to == from {
            return;
        }
        tabs.insert(to, tab_id.to_string());
        pane.tabs = tabs;
        cx.notify();
    }

    /// Moves a tab to another pane, keeping its live connection/terminal.
    pub fn move_tab_to_pane(
        &mut self,
        tab_id: &str,
        pane_id: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if !self.panes.contains_key(pane_id) {
            return;
        }
        let Some(old_pane) = self
            .sessions
            .get(tab_id)
            .map(|session| session.pane_id.clone())
        else {
            return;
        };
        if old_pane == pane_id {
            self.move_tab(tab_id, index, cx);
            return;
        }
        if let Some(pane) = self.panes.get_mut(&old_pane) {
            pane.tabs.retain(|id| id != tab_id);
            if pane.active_tab.as_deref() == Some(tab_id) {
                pane.active_tab = pane.tabs.last().cloned();
            }
        }
        if let Some(pane) = self.panes.get_mut(pane_id) {
            let to = index.min(pane.tabs.len());
            pane.tabs.insert(to, tab_id.to_string());
            pane.active_tab = Some(tab_id.to_string());
        }
        if let Some(session) = self.sessions.get_mut(tab_id) {
            session.pane_id = pane_id.to_string();
        }
        self.active_pane = pane_id.to_string();
        self.focus_kind = FocusKind::Terminal;
        self.settle_pane(&old_pane, cx);
        self.on_active_session_changed(cx);
        self.refresh_terminal_sizes(cx);
        self.reveal_tab(pane_id, tab_id, cx);
        cx.notify();
    }

    /// Moves a tab into a new pane split off `target_pane` on `side`.
    pub fn split_pane_with_tab(
        &mut self,
        target_pane: &str,
        side: SplitSide,
        tab_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.sessions.get(tab_id) else {
            return;
        };
        if !self.panes.contains_key(target_pane) {
            return;
        }
        let old_pane = session.pane_id.clone();
        if old_pane == target_pane
            && let Some(pane) = self.panes.get(target_pane)
            && pane.tabs.len() == 1
            && pane.tabs.first().map(String::as_str) == Some(tab_id)
        {
            return;
        }
        let new_pane = self.new_pane();
        self.layout = self.layout.clone().split_pane(target_pane, side, &new_pane);
        if let Some(pane) = self.panes.get_mut(&old_pane) {
            pane.tabs.retain(|id| id != tab_id);
            if pane.active_tab.as_deref() == Some(tab_id) {
                pane.active_tab = pane.tabs.last().cloned();
            }
        }
        if let Some(pane) = self.panes.get_mut(&new_pane) {
            pane.tabs.push(tab_id.to_string());
            pane.active_tab = Some(tab_id.to_string());
        }
        if let Some(session) = self.sessions.get_mut(tab_id) {
            session.pane_id = new_pane.clone();
        }
        self.active_pane = new_pane;
        self.focus_kind = FocusKind::Terminal;
        self.settle_pane(&old_pane, cx);
        self.on_active_session_changed(cx);
        self.refresh_terminal_sizes(cx);
        cx.notify();
    }

    /// Settles a pane after a tab left it: shows its last remaining tab,
    /// or folds the empty pane away and hands focus to the pane before it.
    fn settle_pane(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(pane_id) else {
            return;
        };
        let remaining = pane.tabs.clone();
        if !remaining.is_empty() {
            let active_ok = pane
                .active_tab
                .as_ref()
                .is_some_and(|id| remaining.iter().any(|tab| tab == id));
            if !active_ok {
                let next = remaining.last().cloned();
                if let Some(pane) = self.panes.get_mut(pane_id) {
                    pane.active_tab = next.clone();
                }
                if let Some(next) = next {
                    self.reveal_tab(pane_id, &next, cx);
                }
            }
            return;
        }
        let before_ids = self.layout.pane_ids();
        if before_ids.len() <= 1 {
            if let Some(pane) = self.panes.get_mut(pane_id) {
                pane.active_tab = None;
            }
            return;
        }
        let index = before_ids.iter().position(|id| id == pane_id).unwrap_or(0);
        let len = before_ids.len();
        let previous = before_ids.get((index + len - 1) % len).cloned();
        if let Some(tree) = self.layout.clone().remove_pane(pane_id) {
            self.layout = tree;
        }
        self.panes.remove(pane_id);
        self.remove_pane_state(pane_id);
        if self.active_pane == pane_id
            && let Some(next) = previous
                .filter(|id| self.panes.contains_key(id))
                .or_else(|| self.layout.pane_ids().first().cloned())
        {
            self.active_pane = next;
        }
        if !self.panes.contains_key(&self.active_pane)
            && let Some(next) = self.layout.pane_ids().first().cloned()
        {
            self.active_pane = next;
        }
        self.on_active_session_changed(cx);
        self.refresh_terminal_sizes(cx);
    }

    pub fn cycle_pane(&mut self, forward: bool) {
        let ids = self.layout.pane_ids();
        if ids.is_empty() {
            return;
        }
        let current = ids
            .iter()
            .position(|id| id == &self.active_pane)
            .unwrap_or(0);
        let next = if forward {
            (current + 1) % ids.len()
        } else {
            (current + ids.len() - 1) % ids.len()
        };
        self.active_pane = ids[next].clone();
    }

    pub fn cycle_tab(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(&self.active_pane) else {
            return;
        };
        if pane.tabs.is_empty() {
            return;
        }
        let current = pane
            .active_tab
            .as_ref()
            .and_then(|id| pane.tabs.iter().position(|t| t == id))
            .unwrap_or(0);
        let next = if forward {
            (current + 1) % pane.tabs.len()
        } else {
            (current + pane.tabs.len() - 1) % pane.tabs.len()
        };
        let id = pane.tabs[next].clone();
        self.activate_tab(&id, cx);
    }

    /// Selects the tab carrying this stable number (Alt/Cmd+1..9).
    pub fn select_tab_number(&mut self, number: usize, cx: &mut Context<Self>) {
        let id = self
            .sessions
            .values()
            .find(|session| session.number as usize == number)
            .map(|session| session.id.clone());
        if let Some(id) = id {
            self.activate_tab(&id, cx);
        }
    }

    // --- window size / terminal grid ----------------------------------------

    pub fn update_window_size(&mut self, window: &Window, cx: &mut Context<Self>) {
        let size = window.viewport_size();
        let next = (f32::from(size.width), f32::from(size.height));
        let scale_factor = window.scale_factor();
        let scale_changed = (scale_factor - self.window_scale_factor).abs() > f32::EPSILON;
        self.window_scale_factor = scale_factor;
        let size_changed =
            (next.0 - self.window_size.0).abs() > 1.0 || (next.1 - self.window_size.1).abs() > 1.0;
        if size_changed || scale_changed {
            self.window_size = next;
            self.refresh_terminal_sizes(cx);
        }
    }

    fn current_window_geometry(window: &Window) -> Option<WindowGeometry> {
        let bounds = window.window_bounds();
        let restore = bounds.get_bounds();
        let width = f32::from(restore.size.width).round();
        let height = f32::from(restore.size.height).round();
        if width < 1.0 || height < 1.0 {
            return None;
        }
        Some(WindowGeometry {
            width: width as u32,
            height: height as u32,
            maximized: matches!(bounds, WindowBounds::Maximized(_)),
        })
    }

    fn note_window_geometry(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(geometry) = Self::current_window_geometry(window) else {
            return;
        };
        if self.saved_window_geometry == Some(geometry) {
            return;
        }
        self.saved_window_geometry = Some(geometry);
        self.window_geometry_gen = self.window_geometry_gen.wrapping_add(1);
        let generation = self.window_geometry_gen;
        // Resizing fires many bounds events; persist once the drag settles.
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let _ = this.update(cx, |app, _| {
                if app.window_geometry_gen == generation
                    && let Some(geometry) = app.saved_window_geometry
                    && let Err(error) = app.service.save_window_geometry(geometry)
                {
                    edgeterm_core::log_error!("EdgeTerm: could not save window geometry: {error}");
                }
            });
        })
        .detach();
    }

    /// Saves the window size immediately, cancelling any debounced write.
    pub fn persist_window_geometry(&mut self, window: &Window) {
        let Some(geometry) = Self::current_window_geometry(window) else {
            return;
        };
        self.saved_window_geometry = Some(geometry);
        self.window_geometry_gen = self.window_geometry_gen.wrapping_add(1);
        if let Err(error) = self.service.save_window_geometry(geometry) {
            edgeterm_core::log_error!("EdgeTerm: could not save window geometry: {error}");
        }
    }

    /// Panels shown in a dock, honoring visibility and the rule that FTP/SFTP
    /// sessions hide the Filer because they bring their own file workspace.
    pub fn dock_panels(&self, dock: DockSlot) -> Vec<PanelName> {
        let file_mode = self.active_is_file_session();
        self.settings
            .panel_docks
            .list(dock)
            .iter()
            .copied()
            .filter(|panel| {
                self.settings.panel_visible(*panel) && !(*panel == PanelName::Filer && file_mode)
            })
            .collect()
    }

    fn panel_shown_in_dock(&self, panel: PanelName, file_mode: bool) -> bool {
        self.settings.panel_visible(panel) && !(panel == PanelName::Filer && file_mode)
    }

    /// Whether a dock currently shows at least one panel, without allocating
    /// the panel list on every layout query.
    pub fn dock_has_panels(&self, dock: DockSlot) -> bool {
        let file_mode = self.active_is_file_session();
        self.settings
            .panel_docks
            .list(dock)
            .iter()
            .any(|panel| self.panel_shown_in_dock(*panel, file_mode))
    }

    fn bottom_only_sender(&self) -> bool {
        let file_mode = self.active_is_file_session();
        let mut panels = self
            .settings
            .panel_docks
            .list(DockSlot::Bottom)
            .iter()
            .copied()
            .filter(|panel| self.panel_shown_in_dock(*panel, file_mode));
        matches!(
            (panels.next(), panels.next()),
            (Some(PanelName::Sender), None)
        )
    }

    pub fn sender_compact(&self) -> bool {
        self.bottom_only_sender() && self.settings.sender_collapsed
    }

    /// Whether the bottom dock holds the Sender and nothing else, which is the
    /// only case that raises its minimum height and allows collapsing.
    pub fn bottom_is_sender_only(&self) -> bool {
        self.bottom_only_sender() && self.settings.show_sender_panel
    }

    /// Effective width of a side dock: its own setting, clamped so both side
    /// docks together always leave room for the minimum workspace.
    pub fn sidebar_width_px(&self, dock: DockSlot) -> f32 {
        let raw = match dock {
            DockSlot::Right => self.settings.right_sidebar_width,
            _ => self.settings.sidebar_width,
        };
        raw.clamp(SIDEBAR_MIN, SIDEBAR_MAX)
            .min(self.sidebar_max_width())
    }

    /// Largest width a side dock can take while still leaving the minimum
    /// workspace width, shared between the visible side docks.
    pub fn sidebar_max_width(&self) -> f32 {
        let count = usize::from(self.dock_has_panels(DockSlot::Left))
            + usize::from(self.dock_has_panels(DockSlot::Right));
        let count = count.max(1) as f32;
        let (w, _) = self.app_body_pixels();
        ((w - MIN_WORKSPACE_W) / count).max(SIDEBAR_MIN)
    }

    /// Largest bottom dock height that keeps the minimum workspace height.
    pub fn bottom_drag_max(&self) -> f32 {
        let (_, h) = self.app_body_pixels();
        (h - MIN_WORKSPACE_H).max(BOTTOM_MIN)
    }

    pub fn bottom_dock_height(&self) -> f32 {
        let raw = if self.sender_compact() {
            SENDER_COMPACT_H
        } else if self.bottom_is_sender_only() {
            self.settings
                .bottom_height
                .clamp(BOTTOM_MIN_SENDER, BOTTOM_MAX)
        } else {
            self.settings.bottom_height.clamp(BOTTOM_MIN, BOTTOM_MAX)
        };
        if !self.dock_has_panels(DockSlot::Bottom) {
            return raw;
        }
        raw.min(self.bottom_drag_max().max(SENDER_COMPACT_H))
    }

    /// Pixel size of the app body below the menu bar.
    pub fn app_body_pixels(&self) -> (f32, f32) {
        let (w, h) = self.window_size;
        (w.max(1.0), (h - MENU_H).max(1.0))
    }

    /// Pixel size available to the workspace after side/bottom docks are
    /// removed. Docks meet the workspace edge to edge with no splitter gap.
    pub fn workspace_pixels(&self) -> (f32, f32) {
        let (w, h) = self.app_body_pixels();
        let left = if self.dock_has_panels(DockSlot::Left) {
            self.sidebar_width_px(DockSlot::Left)
        } else {
            0.0
        };
        let right = if self.dock_has_panels(DockSlot::Right) {
            self.sidebar_width_px(DockSlot::Right)
        } else {
            0.0
        };
        let bottom = if self.dock_has_panels(DockSlot::Bottom) {
            self.bottom_dock_height()
        } else {
            0.0
        };
        ((w - left - right).max(0.0), (h - bottom).max(0.0))
    }

    pub fn terminal_font_family(&self) -> String {
        self.settings
            .font_family
            .clone()
            .unwrap_or_else(|| self.monospace_family.clone())
    }

    /// The buffer font with installed Nerd Font symbol families appended as
    /// fallbacks, mirroring the reference's `fontStack("mono", ...)` chain.
    pub fn terminal_font(&self) -> gpui::Font {
        let mut font = font(self.terminal_font_family());
        if !self.symbol_fonts.is_empty() {
            font.fallbacks = Some(gpui::FontFallbacks::from_fonts(self.symbol_fonts.clone()));
        }
        font
    }

    pub fn panel_font_family(&self) -> String {
        self.settings
            .panel_font_family
            .clone()
            .unwrap_or_else(|| self.terminal_font_family())
    }

    /// Advance width of one terminal cell for the configured buffer font.
    pub fn measure_terminal_cell_width(&self, text_system: &TextSystem) -> f32 {
        let family = self.terminal_font_family();
        let font_id = text_system.resolve_font(&font(family));
        let width = f32::from(text_system.layout_width(font_id, px(self.settings.font_size), 'm'));
        if width > 0.0 {
            width
        } else {
            (self.settings.font_size * 0.60).max(4.0)
        }
    }

    pub fn refresh_terminal_cell_width(&mut self, cx: &App) {
        let font_family = self.settings.font_family.as_deref();
        let font_size = self.settings.font_size;
        let unchanged = self
            .terminal_cell_key
            .as_ref()
            .is_some_and(|(family, monospace, size)| {
                family.as_deref() == font_family
                    && monospace == &self.monospace_family
                    && *size == font_size
            });
        if unchanged {
            return;
        }
        let text_system = cx.text_system();
        self.terminal_cell_w = self.measure_terminal_cell_width(text_system.as_ref());
        self.terminal_cell_key = Some((
            self.settings.font_family.clone(),
            self.monospace_family.clone(),
            font_size,
        ));
    }

    pub fn terminal_cell_width(&self) -> f32 {
        if self.terminal_cell_w > 0.0 {
            self.terminal_cell_w
        } else {
            (self.settings.font_size * 0.60).max(4.0)
        }
    }

    /// GPUI snaps every authored length to whole device pixels before layout.
    /// Mirror that rounding so terminal metrics used for mouse mapping match
    /// the boxes GPUI actually lays out (e.g. a 17.5px row becomes 17px).
    pub fn terminal_line_height(&self) -> f32 {
        let raw = (self.settings.font_size * self.settings.line_height).max(8.0);
        device_snapped(raw, self.window_scale_factor)
    }

    /// Width of a run that starts at `start_col` and spans `cols` cells.
    /// Snapping cumulative boundaries instead of each run avoids rounding
    /// drift between adjacent colour runs and the mouse cell mapping.
    pub fn terminal_run_width(&self, start_col: u16, cols: u16) -> f32 {
        let cell_w = self.terminal_cell_width().max(1.0);
        let scale = self.window_scale_factor;
        let start = device_snapped(start_col as f32 * cell_w, scale);
        let end = device_snapped((start_col + cols) as f32 * cell_w, scale);
        (end - start).max(0.0)
    }

    fn terminal_grid(&self, pane_id: &str) -> (u16, u16) {
        let session = self
            .panes
            .get(pane_id)
            .and_then(|pane| pane.active_tab.as_ref())
            .and_then(|id| self.sessions.get(id));
        // Prefer the painted grid bounds: they already include tab strips,
        // borders, splitters and the effective (window-clamped) dock widths.
        let measured =
            session.and_then(|session| self.terminal_bounds.lock().get(&session.id).copied());
        let (avail_w, avail_h) = match measured {
            Some(bounds) => (f32::from(bounds.size.width), f32::from(bounds.size.height)),
            None => {
                let (ws_w, ws_h) = self.workspace_pixels();
                let (pane_w, pane_h) = self
                    .layout
                    .pane_pixels(ws_w, ws_h)
                    .into_iter()
                    .find(|(id, _, _)| id == pane_id)
                    .map(|(_, w, h)| (w, h))
                    .unwrap_or((ws_w, ws_h));
                // One-pixel border on each side plus the tab strip.
                (
                    (pane_w - 2.0).max(1.0),
                    (pane_h - TAB_STRIP_H - 2.0).max(1.0),
                )
            }
        };
        let cell_w = self.terminal_cell_width().max(1.0);
        let line_h = self.terminal_line_height();
        let gutter_shown = session
            .and_then(|session| session.term.as_ref())
            .map(|term| self.gutter_width() > 0.0 && !term.screen().alternate_screen())
            .unwrap_or(self.gutter_width() > 0.0);
        let gutter = if gutter_shown {
            self.gutter_width()
        } else {
            0.0
        };
        // The gutter column is drawn in front of the text grid, so reserve it
        // when deciding how many columns fit; otherwise the rightmost columns
        // spill past the pane edge and mouse mapping drifts.
        let text_w = (avail_w - gutter).max(cell_w);
        let cols = ((text_w / cell_w).floor() as i32).clamp(10, 500) as u16;
        let rows = ((avail_h / line_h).floor() as i32).clamp(2, 300) as u16;
        (cols, rows)
    }

    /// Applies the current grid sizes to every session; returns whether any
    /// session changed.
    fn apply_terminal_sizes(&mut self) -> bool {
        let pane_ids = self.layout.pane_ids();
        let mut updates: Vec<(String, u16, u16)> = Vec::new();
        for pane_id in &pane_ids {
            let (cols, rows) = self.terminal_grid(pane_id);
            for session in self.sessions.values() {
                if &session.pane_id == pane_id && (session.cols != cols || session.rows != rows) {
                    updates.push((session.id.clone(), cols, rows));
                }
            }
        }
        let changed = !updates.is_empty();
        for (id, cols, rows) in updates {
            let mut tmux_resized = false;
            if let Some(session) = self.sessions.get_mut(&id) {
                session.cols = cols;
                session.rows = rows;
                if let Some(term) = session.term.as_mut() {
                    term.resize(cols, rows);
                }
                if let Some(tmux) = session.tmux.as_mut()
                    && tmux.visible
                    && tmux.connected
                {
                    tmux.resize_window(cols, rows);
                    tmux_resized = true;
                }
            }
            if !tmux_resized && let Err(error) = self.service.resize_session(&id, cols, rows) {
                edgeterm_core::log_error!("EdgeTerm: could not resize session {id}: {error}");
            }
        }
        changed
    }

    pub fn refresh_terminal_sizes(&mut self, cx: &mut Context<Self>) {
        self.refresh_terminal_cell_width(cx);
        self.apply_terminal_sizes();
        cx.notify();
        // The tab strip width and the painted grid bounds are measurable only
        // after the next layout frame.
        Self::schedule_tab_strip_refresh(cx);
        Self::schedule_measured_terminal_refresh(cx);
    }

    fn schedule_measured_terminal_refresh(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(64))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.apply_terminal_sizes() {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn schedule_tab_strip_refresh(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(32))
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    // --- core events --------------------------------------------------------

    pub fn handle_core_event(&mut self, event: CoreEvent, cx: &mut Context<Self>) {
        match event {
            CoreEvent::Output { id, mut data } => {
                // Control mode owns the byte stream while tmux integration is
                // active; a file transfer sentry must not read it.
                if let Some(session) = self.sessions.get(&id) {
                    let tmux_active = session.tmux.as_ref().is_some_and(|tmux| tmux.visible);
                    if !tmux_active {
                        if session.xmodem.is_active() {
                            session.xmodem.consume(&data);
                            data.clear();
                        } else {
                            data = session.zmodem.consume(&data);
                        }
                    }
                } else {
                    data.clear();
                }
                if !data.is_empty() {
                    let is_active = self.active_session_id_ref() == Some(id.as_str());
                    self.feed_session_output(&id, &data, is_active, cx);
                }
            }
            CoreEvent::State { id, state, message } => {
                let lang = self.lang().to_string();
                let message =
                    message.map(|message| crate::i18n::localize_diagnostic_text(&lang, &message));
                let closed_line = closed_session_line(&lang);
                let error_line = message.as_ref().map(|message| {
                    format!(
                        "\r\n{}\r\n",
                        crate::i18n::translate(
                            &lang,
                            "[error: {msg}]",
                            &[("msg", message.as_str())]
                        )
                    )
                });
                let mut failure_message = None;
                if let Some(session) = self.sessions.get_mut(&id) {
                    match state.as_str() {
                        "connected" => {
                            session.state = ConnState::Connected;
                            session.message = message;
                        }
                        "closed" => {
                            session.state = ConnState::Closed;
                            session.message = message.clone();
                            session.connection_ended();
                            if let Some(term) = session.term.as_mut() {
                                term.process(closed_line.as_bytes());
                            }
                        }
                        "error" => {
                            session.state = ConnState::Error;
                            session.message = message.clone();
                            failure_message = message;
                            session.connection_ended();
                            if let Some(term) = session.term.as_mut()
                                && let Some(line) = &error_line
                            {
                                term.process(line.as_bytes());
                            }
                        }
                        _ => {}
                    }
                }
                if state == "connected" {
                    self.session_dialog_connect_succeeded(&id, cx);
                } else if let Some(message) = failure_message {
                    self.session_dialog_connect_failed(&id, &message, cx);
                }
                self.on_active_session_changed(cx);
            }
            CoreEvent::AuthPrompt(prompt) => {
                self.open_auth_dialog(prompt, cx);
            }
            CoreEvent::Progress { transfer, progress } => {
                update_transfer_progress(
                    self,
                    transfer.as_deref(),
                    progress.transferred,
                    progress.total,
                );
            }
        }
    }

    /// Feeds ordinary session output to the terminal screen model.
    /// Routes input to the active tmux pane when control mode owns the
    /// session, otherwise to the raw session transport.
    pub fn write_session_input(&mut self, session_id: &str, text: &str) -> Result<(), String> {
        if let Some(session) = self.sessions.get_mut(session_id)
            && let Some(tmux) = session.tmux.as_mut()
            && tmux.visible
        {
            return if tmux.write(text) {
                Ok(())
            } else {
                Err(self.tr("Target sessions are busy").to_string())
            };
        }
        let language = self.lang();
        self.service
            .write_session(session_id, text)
            .map_err(|error| crate::i18n::localize_diagnostic_text(language, &error.to_string()))
    }

    pub fn feed_session_output(
        &mut self,
        id: &str,
        data: &[u8],
        is_active: bool,
        cx: &mut Context<Self>,
    ) {
        let mut clipboard_writes = Vec::new();
        let mut removed_panes = Vec::new();
        let transfer_active = self
            .sessions
            .get(id)
            .is_some_and(|session| session.is_transfer_active());
        let mut reported_cwd = false;
        if let Some(session) = self.sessions.get_mut(id) {
            let mut tmux_chunks: Vec<Vec<u8>> = Vec::new();
            let mut joined = Vec::new();
            let base_data: &[u8] = if let Some(tmux) = session.tmux.as_mut() {
                tmux.receive(data, &mut tmux_chunks, transfer_active);
                removed_panes = tmux.take_removed_panes();
                match tmux_chunks.len() {
                    0 => &[],
                    1 => &tmux_chunks[0],
                    _ => {
                        let total: usize = tmux_chunks.iter().map(Vec::len).sum();
                        joined.reserve(total);
                        for chunk in &tmux_chunks {
                            joined.extend_from_slice(chunk);
                        }
                        &joined
                    }
                }
            } else {
                data
            };
            if session.ai_session && session.ai_turn {
                session.ai_last_activity_at = Some(std::time::Instant::now());
            }
            clipboard_writes = session.osc52.feed(base_data);
            let was_running = session.command_activity == CommandActivity::Running;
            let mut markers = Vec::new();
            let mut new_cwd = None;
            let mut prompt_returned = false;
            let mut responses = Vec::new();
            if let Some(term) = session.term.as_mut() {
                session.scrollback_len = term.process(base_data);
                new_cwd = term.take_cwd();
                markers = term.take_markers();
                responses = term.take_responses();
                let _ = term.take_title();
                if was_running && let Some(line) = term.cursor_line_text() {
                    prompt_returned = is_input_prompt(&line);
                }
            }
            if !responses.is_empty()
                && session.tmux.as_ref().is_none_or(|tmux| !tmux.visible)
                && let Err(error) = self
                    .service
                    .sessions
                    .send(id, edgeterm_core::session::SessionCommand::Write(responses))
            {
                edgeterm_core::log_error!(
                    "EdgeTerm: could not answer a terminal query from session {id}: {error}"
                );
            }
            if let Some(cwd) = new_cwd {
                session.reported_cwd = Some(cwd);
                reported_cwd = true;
            }
            let mut started = false;
            let mut finished = false;
            for marker in markers {
                match marker {
                    Osc133Marker::CommandExecuted => started = true,
                    Osc133Marker::CommandFinished | Osc133Marker::PromptStart => finished = true,
                    Osc133Marker::CommandStart => {}
                }
            }
            if started {
                session.begin_command(None);
            }
            if finished || prompt_returned {
                session.finish_command(is_active);
            }
        }
        if reported_cwd && is_active {
            self.note_active_cwd_report(id, cx);
        }
        if !removed_panes.is_empty() {
            let mut bounds = self.tmux_pane_bounds.lock();
            for pane in removed_panes {
                bounds.remove(&pane);
            }
        }
        for text in clipboard_writes {
            self.program_clipboard_write(id, text, cx);
        }
        if self.find.open
            && !self.find.applied.is_empty()
            && self.active_session_id_ref() == Some(id)
        {
            self.schedule_find_refresh(cx);
        }
    }

    fn start_crash_watch(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let pending = crate::crash_report::pending_crash().is_some();
                if pending && this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn start_remote_edit_pump(
        &self,
        rx: async_channel::Receiver<crate::remote_edit::RemoteEditEvent>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                let ok = this.update(cx, |app, cx| {
                    app.handle_remote_edit_event(event);
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn handle_remote_edit_event(&mut self, event: crate::remote_edit::RemoteEditEvent) {
        use crate::remote_edit::RemoteEditStatus;
        match event.status {
            RemoteEditStatus::Uploading => {
                let message = self.tr_args(
                    "Uploading {name} back to {path}…",
                    &[("name", &event.name), ("path", &event.remote_path)],
                );
                self.toast(message);
            }
            RemoteEditStatus::Synced => {
                let message = self.tr_args(
                    "{name} saved to {path}",
                    &[("name", &event.name), ("path", &event.remote_path)],
                );
                self.toast(message);
            }
            RemoteEditStatus::Error(error) => {
                let message = self.tr_args(
                    "Could not save {name}: {error}",
                    &[("name", &event.name), ("error", &error)],
                );
                self.toast(message);
            }
        }
    }

    fn start_transfer_event_pump(
        &self,
        rx: async_channel::Receiver<TransferEvent>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                let ok = this.update(cx, |app, cx| {
                    app.handle_transfer_event(event, cx);
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// A keystroke inside an agentic CLI opens a turn; the tool's own
    /// repainting keeps it open, and two seconds of quiet end it.
    pub fn note_ai_activity(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let arm = match self.sessions.get_mut(session_id) {
            Some(session) if session.ai_session => {
                session.ai_last_activity_at = Some(std::time::Instant::now());
                if session.ai_turn {
                    false
                } else {
                    session.ai_turn = true;
                    session.command_activity = CommandActivity::Running;
                    session.completed_at = None;
                    session.activity_kind_ai = true;
                    true
                }
            }
            _ => false,
        };
        if !arm {
            return;
        }
        let session_id = session_id.to_string();
        cx.spawn(async move |this, cx| {
            let mut wait = Duration::from_millis(2000);
            loop {
                cx.background_executor().timer(wait).await;
                let outcome = this.update(cx, |app, cx| {
                    let active = app.active_session_id_ref() == Some(session_id.as_str());
                    let session = app.sessions.get_mut(&session_id)?;
                    if !session.ai_session || !session.ai_turn {
                        return None;
                    }
                    let quiet = session
                        .ai_last_activity_at
                        .map(|at| at.elapsed())
                        .unwrap_or(Duration::ZERO);
                    if quiet < Duration::from_millis(2000) {
                        return Some(Duration::from_millis(2000) - quiet);
                    }
                    session.ai_turn = false;
                    session.finish_command(active);
                    cx.notify();
                    None
                });
                match outcome {
                    Ok(Some(next)) => wait = next,
                    _ => break,
                }
            }
        })
        .detach();
    }

    pub fn handle_transfer_event(&mut self, event: TransferEvent, cx: &mut Context<Self>) {
        match event {
            TransferEvent::Notice {
                session_id,
                message,
                kind,
            } => {
                let generation = self.transfer_notice_counter;
                self.transfer_notice_counter += 1;
                if let Some(session) = self.sessions.get_mut(&session_id) {
                    session.transfer_notice = Some(TransferNotice {
                        message,
                        kind,
                        generation,
                    });
                }
                if kind != TransferNoticeKind::Active {
                    let delay = if kind == TransferNoticeKind::Error {
                        7000
                    } else {
                        4500
                    };
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(delay))
                            .await;
                        let _ = this.update(cx, |app, cx| {
                            if let Some(session) = app.sessions.get_mut(&session_id)
                                && session
                                    .transfer_notice
                                    .as_ref()
                                    .is_some_and(|notice| notice.generation == generation)
                            {
                                session.transfer_notice = None;
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
            }
            TransferEvent::ToTerminal { session_id, bytes } => {
                let is_active = self.active_session_id_ref() == Some(session_id.as_str());
                self.feed_session_output(&session_id, &bytes, is_active, cx);
            }
            TransferEvent::ZmodemOffer {
                session_id,
                name,
                respond,
            } => {
                let title = self.tr_args("Save received file: {name}", &[("name", &name)]);
                let default_path = default_file_path(&crate::zmodem::safe_offered_name(&name));
                self.open_input_dialog(
                    title,
                    vec![InputField {
                        key: "path".into(),
                        label: self.tr("File").to_string(),
                        secret: false,
                    }],
                    InputAction::ZmodemOffer {
                        session_id,
                        respond,
                    },
                    vec![("path".into(), default_path)],
                    cx,
                );
            }
            TransferEvent::ZmodemPickFiles {
                session_id,
                respond,
            } => {
                let title = self.tr("ZMODEM: choose files to send").to_string();
                self.open_input_dialog(
                    title,
                    vec![InputField {
                        key: "path".into(),
                        label: self.tr("Files").to_string(),
                        secret: false,
                    }],
                    InputAction::ZmodemSendFiles {
                        session_id,
                        respond,
                    },
                    Vec::new(),
                    cx,
                );
            }
            TransferEvent::CloseTransferDialog { session_id } => {
                let matches = match &self.dialog {
                    Some(Dialog::Input(dialog)) => match &dialog.action {
                        InputAction::ZmodemSendFiles {
                            session_id: dialog_session,
                            ..
                        }
                        | InputAction::ZmodemOffer {
                            session_id: dialog_session,
                            ..
                        } => *dialog_session == session_id,
                        _ => false,
                    },
                    _ => false,
                };
                if matches {
                    self.dialog = None;
                    self.form.clear();
                    if self.focus_kind == FocusKind::Dialog {
                        self.focus_kind = FocusKind::Terminal;
                    }
                }
            }
            TransferEvent::SessionChanged => {}
        }
    }

    // --- keyboard routing ---------------------------------------------------

    pub fn on_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;

        // An input method owns Enter and Escape while it is composing, in
        // text fields as well as the terminal.
        if !self.ime_marked.is_empty() && !mods.modified() && (key == "enter" || key == "escape") {
            if key == "escape" {
                self.clear_ime_preedit(cx);
            }
            cx.stop_propagation();
            return;
        }

        // While an IME is composing in a non-terminal text field it owns the
        // keyboard: keys forwarded during composition would insert raw
        // pinyin letters on top of the inline preedit.
        if !self.ime_marked.is_empty()
            && !mods.modified()
            && key != "enter"
            && key != "escape"
            && key != "tab"
            && self.ime_field_target()
        {
            cx.stop_propagation();
            return;
        }

        // Escape abandons a panel/divider or tab drag before anything else sees it.
        if key == "escape" && !mods.modified() {
            if self.drag.is_some() {
                self.cancel_drag(cx);
                return;
            }
            if self.tab_drag.is_some() {
                self.cancel_tab_drag(cx);
                return;
            }
        }

        // A program's clipboard write prompt captures keys like a modal.
        if self.clipboard_prompt.is_some() {
            if key == "escape" && !mods.modified() {
                self.deny_clipboard_prompt(cx);
            } else if key == "enter" && !mods.modified() {
                self.allow_clipboard_prompt(cx);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Shortcut recording in the shortcuts dialog.
        if let Some(Dialog::Shortcuts { recording, .. }) = &self.dialog
            && recording.is_some()
        {
            if key == "escape" && !mods.modified() {
                if let Some(Dialog::Shortcuts { recording, .. }) = self.dialog.as_mut() {
                    *recording = None;
                }
            } else if let Some(chord) = chord_from_key(key, mods) {
                self.record_shortcut(chord, cx);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Dialogs take all keys. Stopping propagation also keeps the platform
        // from re-delivering the same key as text through the IME handler.
        if self.dialog.is_some() {
            self.handle_dialog_key(event, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Find overlay.
        if self.find.open && self.focus_kind == FocusKind::Find {
            self.handle_find_key(event, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Context menu.
        if self.context_menu.is_some() && key == "escape" {
            self.context_menu = None;
            self.context_submenu = None;
            cx.notify();
            return;
        }

        // Inline path editing in a file browser toolbar.
        if let FocusKind::FilerPath(side) = self.focus_kind.clone() {
            // The path field owns the keyboard while it has focus; stopping
            // propagation keeps the platform from inserting the key again.
            cx.stop_propagation();
            if key == "escape" && !mods.modified() {
                self.filer_path_edit = None;
                self.focus_kind = FocusKind::FileList(side);
                cx.notify();
                return;
            }
            if key == "enter" && !mods.modified() {
                self.submit_filer_path_edit(side, cx);
                return;
            }
            let Some((_, edit)) = self.filer_path_edit.as_mut() else {
                self.focus_kind = FocusKind::FileList(side);
                return;
            };
            if key == "v" && !mods.alt && !mods.shift && (mods.control || mods.platform) {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    edit.insert(&text.replace(['\r', '\n'], " "));
                }
                cx.notify();
                return;
            }
            if !mods.control && !mods.platform {
                match key {
                    "backspace" => edit.backspace(),
                    "delete" => edit.delete(),
                    "left" => edit.left(),
                    "right" => edit.right(),
                    "home" => edit.home(),
                    "end" => edit.end(),
                    _ => {
                        if let Some(ch) = event.keystroke.key_char.as_deref()
                            && !ch.is_empty()
                            && ch != "\r"
                            && ch != "\n"
                        {
                            edit.insert(ch);
                        }
                    }
                }
                cx.notify();
                return;
            }
            // A text field owns every key while it has focus; app shortcuts
            // such as Ctrl+Shift+W must not fire from inside it.
            cx.notify();
            return;
        }

        // File list type-to-select and navigation.
        if let FocusKind::FileList(side) = self.focus_kind.clone()
            && self.handle_file_list_key(&side, event, cx)
        {
            cx.notify();
            return;
        }

        // Session panel filter input.
        if self.focus_kind == FocusKind::SessionFilter {
            // The filter owns the keyboard while it has focus; stopping
            // propagation keeps the platform from inserting the key again.
            cx.stop_propagation();
            if key == "escape" && !mods.modified() {
                self.session_filter.clear();
                self.focus_kind = FocusKind::Terminal;
                cx.notify();
                return;
            }
            if key == "v" && !mods.alt && !mods.shift && (mods.control || mods.platform) {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.session_filter.insert(&text.replace(['\r', '\n'], " "));
                }
                cx.notify();
                return;
            }
            if !mods.control && !mods.platform {
                match key {
                    "backspace" => self.session_filter.backspace(),
                    "delete" => self.session_filter.delete(),
                    "left" => self.session_filter.left(),
                    "right" => self.session_filter.right(),
                    "home" => self.session_filter.home(),
                    "end" => self.session_filter.end(),
                    _ => {
                        if let Some(ch) = event.keystroke.key_char.as_deref()
                            && !ch.is_empty()
                            && ch != "\r"
                            && ch != "\n"
                        {
                            self.session_filter.insert(ch);
                        }
                    }
                }
                cx.notify();
                return;
            }
            cx.notify();
            return;
        }

        // Sender text fields.
        if matches!(
            self.focus_kind,
            FocusKind::SenderInput
                | FocusKind::SenderName
                | FocusKind::SenderSearch
                | FocusKind::SenderEvery
                | FocusKind::SenderTimes
        ) && self.handle_sender_key(event, cx)
        {
            // Sender fields own the keyboard; stopping propagation keeps the
            // platform from inserting the same key twice.
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Application shortcuts.
        if let Some(action) = self.settings.shortcuts.match_shortcut(key, &mods) {
            // A copy binding that is a bare Ctrl+letter must still reach the
            // shell when nothing is selected, so Ctrl+C keeps interrupting.
            let bare_ctrl_letter = mods.control
                && !mods.alt
                && !mods.shift
                && !mods.platform
                && key.len() == 1
                && key.chars().all(|ch| ch.is_ascii_alphabetic());
            if action == crate::shortcuts::AppShortcut::Copy
                && bare_ctrl_letter
                && !self.active_has_selection()
            {
                self.handle_terminal_key(event, cx);
                cx.notify();
                return;
            }
            self.perform_app_shortcut(action, cx);
            return;
        }

        // Escape closes find or menu or context menu.
        if key == "escape" && !mods.modified() {
            if self.find.open {
                self.close_find(cx);
                return;
            }
            if self.open_menu.is_some() {
                self.open_menu = None;
                self.open_submenu = None;
                cx.notify();
                return;
            }
            if self.context_menu.is_some() {
                self.context_menu = None;
                self.context_submenu = None;
                cx.notify();
                return;
            }
        }

        // Terminal input.
        self.handle_terminal_key(event, cx);
        cx.notify();
    }

    fn handle_file_list_key(
        &mut self,
        side: &SideRef,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if key == "escape" && !mods.modified() {
            self.focus_kind = FocusKind::Terminal;
            self.file_type_run = None;
            return true;
        }
        let entries: Vec<FileEntry> = self
            .browser_ref(side)
            .map(|browser| browser.sorted_entries().into_iter().cloned().collect())
            .unwrap_or_default();
        if entries.is_empty() {
            return false;
        }
        let order: Vec<String> = entries.iter().map(|entry| entry.path.clone()).collect();
        if (key == "arrowdown" || key == "arrowup") && !mods.modified() {
            let current = self
                .browser_ref(side)
                .and_then(|browser| browser.anchor.clone())
                .and_then(|anchor| order.iter().position(|path| path == &anchor));
            let next = match (current, key) {
                (Some(index), "arrowdown") => (index + 1).min(order.len() - 1),
                (Some(index), _) => index.saturating_sub(1),
                (None, "arrowdown") => 0,
                (None, _) => order.len() - 1,
            };
            if let Some(browser) = self.browser_mut(side) {
                browser.selected.clear();
                browser.selected.insert(order[next].clone());
                browser.anchor = Some(order[next].clone());
            }
            self.file_type_run = None;
            return true;
        }
        if key == "enter" && !mods.modified() {
            let target = self.browser_ref(side).and_then(|browser| {
                browser
                    .anchor
                    .clone()
                    .or_else(|| browser.selected.iter().next().cloned())
            });
            if let Some(path) = target
                && let Some(entry) = entries.iter().find(|entry| entry.path == path)
            {
                let item = FileItem {
                    path: entry.path.clone(),
                    name: entry.name.clone(),
                    is_dir: entry.is_dir,
                    is_symlink: entry.is_symlink,
                };
                self.activate_file_entry(side.clone(), item, cx);
            }
            return true;
        }
        if mods.control || mods.platform || mods.alt {
            return false;
        }
        let Some(key_char) = event.keystroke.key_char.as_deref() else {
            return false;
        };
        let now = std::time::Instant::now();
        let run = self
            .file_type_run
            .as_ref()
            .filter(|(run_side, _)| run_side == side)
            .map(|(_, run)| run);
        let anchor = self
            .browser_ref(side)
            .and_then(|browser| browser.anchor.clone());
        let Some((new_run, index)) = crate::file_selection::type_to_select(
            &entries,
            anchor.as_deref(),
            run,
            key_char,
            mods.control,
            mods.platform,
            mods.alt,
            false,
            now,
        ) else {
            return false;
        };
        self.file_type_run = Some((side.clone(), new_run));
        if index >= 0 {
            let path = entries[index as usize].path.clone();
            if let Some(browser) = self.browser_mut(side) {
                browser.selected.clear();
                browser.selected.insert(path.clone());
                browser.anchor = Some(path);
            }
        }
        true
    }

    fn find_selection_text(&self) -> String {
        let Some(session) = self.active_session() else {
            return String::new();
        };
        let Some(term) = session.term.as_ref() else {
            return String::new();
        };
        let Some(((r1, c1), (r2, c2))) = session.selection else {
            return String::new();
        };
        if r1 != r2 {
            return String::new();
        }
        let (start, end) = if c1 <= c2 { (c1, c2) } else { (c2, c1) };
        term.visible_row_text(r1, session.scrollback_len, start, end)
            .unwrap_or_default()
    }

    /// Maps the current terminal selection to absolute buffer coordinates (end column exclusive).
    fn find_selection_abs(&mut self) -> Option<FindScope> {
        let session_id = self.active_session_id()?;
        if let Some(pane) = self.tmux_active_pane_mut(&session_id)
            && let Some((start, end)) = pane.selection
        {
            let cols = pane.view.cols;
            let (start, end) = if start <= end {
                (start, end)
            } else {
                (end, start)
            };
            return Some((start, (end.0, end.1.saturating_add(1).min(cols))));
        }
        let session = self.sessions.get(&session_id)?;
        let cols = session.term.as_ref()?.cols;
        let (start, end) = session.selection?;
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        Some((start, (end.0, end.1.saturating_add(1).min(cols))))
    }

    fn reset_find_search(&mut self) {
        self.find.applied.clear();
        self.find.matches.clear();
        self.find.match_count = 0;
        self.find.active = -1;
        self.find.highlight = FindHighlight::default();
        self.find.scope = None;
        self.find.in_selection = false;
        self.find.notice = None;
        self.find.error = None;
        self.find.replaced = None;
        self.find.last_find_selection = None;
        self.find.select_query = true;
    }

    fn schedule_find_refresh(&mut self, cx: &mut Context<Self>) {
        if self.find.refresh_pending {
            self.find.refresh_dirty = true;
            return;
        }
        self.find.refresh_pending = true;
        self.find.refresh_dirty = false;
        self.find.refresh_gen = self.find.refresh_gen.wrapping_add(1);
        let generation = self.find.refresh_gen;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let again = this
                    .update(cx, |app, cx| {
                        if app.find.refresh_gen != generation {
                            return false;
                        }
                        if !app.find.open || app.find.applied.is_empty() {
                            app.find.refresh_pending = false;
                            app.find.refresh_dirty = false;
                            return false;
                        }
                        if app.find.refresh_dirty {
                            app.find.refresh_dirty = false;
                            return true;
                        }
                        app.find.refresh_pending = false;
                        app.run_find(true, true, cx);
                        false
                    })
                    .unwrap_or(false);
                if !again {
                    break;
                }
            }
        })
        .detach();
    }

    /// The pane the tmux workspace is showing, when it owns the area.
    fn tmux_active_pane_mut(&mut self, session_id: &str) -> Option<&mut crate::tmux::TmuxPane> {
        let tmux = self.sessions.get_mut(session_id)?.tmux.as_mut()?;
        if !tmux.visible {
            return None;
        }
        let pane_id = tmux.active_pane.clone()?;
        tmux.panes.get_mut(&pane_id)
    }

    /// Re-runs find with the current query and options, then selects the active match according to direction and incremental semantics.
    pub fn run_find(&mut self, forward: bool, incremental: bool, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id() else {
            return;
        };
        if self
            .sessions
            .get(&session_id)
            .is_some_and(|session| session.is_file_session())
        {
            return;
        }
        let use_tmux = self.tmux_active_pane_mut(&session_id).is_some();
        let query = self.find.query.value.clone();
        let options = self.find.options;
        let scope = self.find.scope;
        let previous_active = self.find.active;
        let previous_span = if previous_active >= 0 {
            self.find
                .matches
                .get(previous_active as usize)
                .map(|matched| (matched.start, matched.end))
        } else {
            None
        };
        let anchor = self.find_selection_abs();
        if anchor != self.find.last_find_selection
            && let Some(range) = anchor
        {
            self.find.replaced = Some(range);
        }
        self.find.applied = query.clone();

        if query.is_empty() {
            self.find.error = None;
            self.find.matches.clear();
            self.find.match_count = 0;
            self.find.active = -1;
            self.find.highlight = build_find_highlight(&[], -1, scope);
            cx.notify();
            return;
        }

        let navigation = (!incremental).then(|| {
            let from = if forward {
                anchor.map(|range| range.1)
            } else {
                anchor.map(|range| range.0)
            };
            (from, forward)
        });
        let outcome = if use_tmux {
            self.tmux_active_pane_mut(&session_id).map(|pane| {
                pane.view
                    .search_buffer_with_navigation(&query, options, scope, navigation)
            })
        } else {
            self.sessions
                .get_mut(&session_id)
                .and_then(|session| session.term.as_mut())
                .map(|term| term.search_buffer_with_navigation(&query, options, scope, navigation))
        };
        let Some(outcome) = outcome else {
            return;
        };
        let (matches, _total_rows, scrollback_len, next) = match outcome {
            Ok(result) => result,
            Err(error) => {
                self.find.error = Some(error);
                self.find.matches.clear();
                self.find.match_count = 0;
                self.find.active = -1;
                self.find.highlight = build_find_highlight(&[], -1, scope);
                cx.notify();
                return;
            }
        };
        self.find.error = None;
        self.find.match_count = matches.len();

        // The stored list is capped at the highlight limit. When it is full,
        // stepping uses the next match found past the cap on the same snapshot.
        let capped = matches.len() >= crate::find::SEARCH_HIGHLIGHT_LIMIT && !incremental;
        let extra: Option<FindMatch> = next.filter(|_| capped);
        let target = if matches.is_empty() {
            -1
        } else if capped {
            if extra.is_some() {
                matches.len() as i32
            } else {
                -1
            }
        } else {
            let mut chosen: Option<usize> = None;
            if incremental && let Some(span) = previous_span {
                chosen = matches
                    .iter()
                    .position(|matched| (matched.start, matched.end) == span);
            }
            if chosen.is_none() {
                let anchor_start = anchor.map(|range| range.0);
                let anchor_end = anchor.map(|range| range.1);
                if forward {
                    let from = if incremental {
                        anchor_start
                    } else {
                        anchor_end
                    };
                    chosen = from.and_then(|position| {
                        matches.iter().position(|matched| matched.start >= position)
                    });
                    if chosen.is_none() {
                        chosen = Some(0);
                    }
                } else {
                    if incremental && let Some(position) = anchor_start {
                        chosen = matches.iter().position(|matched| matched.start == position);
                    }
                    if chosen.is_none() {
                        chosen = anchor_start.and_then(|position| {
                            matches.iter().rposition(|matched| matched.start < position)
                        });
                        if chosen.is_none() {
                            chosen = Some(matches.len() - 1);
                        }
                    }
                }
            }
            chosen.map(|index| index as i32).unwrap_or(-1)
        };

        self.find.matches = matches;
        let highlight_index = if (target as usize) < self.find.matches.len() {
            target
        } else {
            -1
        };
        self.find.active = highlight_index;
        self.find.highlight = build_find_highlight(&self.find.matches, highlight_index, scope);

        if target >= 0 {
            let matched = extra
                .clone()
                .unwrap_or_else(|| self.find.matches[target as usize].clone());
            let (start_abs, end_abs) = (
                matched.start.0,
                matched.end.0.saturating_sub(1).max(matched.start.0),
            );
            if use_tmux {
                let cols = if let Some(pane) = self.tmux_active_pane_mut(&session_id) {
                    pane.view
                        .reveal_abs_range(start_abs, end_abs, scrollback_len);
                    Some(pane.view.cols)
                } else {
                    None
                };
                if let (Some(cols), Some(first), Some(last)) =
                    (cols, matched.segments.first(), matched.segments.last())
                {
                    let r1 = first.row;
                    let c1 = first.start_col.min(cols.saturating_sub(1));
                    let r2 = last.row;
                    let c2 = last.end_col.saturating_sub(1).min(cols.saturating_sub(1));
                    if let Some(pane) = self.tmux_active_pane_mut(&session_id) {
                        pane.selection = Some(((r1, c1), (r2, c2)));
                    }
                    self.find.last_find_selection = Some((matched.start, matched.end));
                }
            } else {
                let cols = if let Some(session) = self.sessions.get_mut(&session_id)
                    && let Some(term) = session.term.as_mut()
                {
                    term.reveal_abs_range(start_abs, end_abs, scrollback_len);
                    session.scrollback_len = scrollback_len;
                    Some(term.cols)
                } else {
                    None
                };
                if let (Some(cols), Some(first), Some(last)) =
                    (cols, matched.segments.first(), matched.segments.last())
                {
                    let r1 = first.row;
                    let c1 = first.start_col.min(cols.saturating_sub(1));
                    let r2 = last.row;
                    let c2 = last.end_col.saturating_sub(1).min(cols.saturating_sub(1));
                    if let Some(session) = self.sessions.get_mut(&session_id) {
                        session.selection = Some(((r1, c1), (r2, c2)));
                    }
                    self.find.last_find_selection = Some((matched.start, matched.end));
                }
            }
        } else if use_tmux {
            if let Some(pane) = self.tmux_active_pane_mut(&session_id) {
                pane.selection = None;
                self.find.last_find_selection = None;
            }
        } else if let Some(session) = self.sessions.get_mut(&session_id) {
            session.selection = None;
            self.find.last_find_selection = None;
        }
        cx.notify();
    }

    pub fn trigger_find_next(&mut self, cx: &mut Context<Self>) {
        if self.find.open {
            self.find_step(true, cx);
        } else {
            self.open_find(cx);
        }
    }

    pub fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.find.query.value.is_empty() {
            self.find.select_query = true;
            self.focus_kind = FocusKind::Find;
            cx.notify();
            return;
        }
        self.run_find(forward, false, cx);
    }

    pub fn toggle_find_option(&mut self, toggle: FindToggle, cx: &mut Context<Self>) {
        match toggle {
            FindToggle::CaseSensitive => {
                self.find.options.case_sensitive = !self.find.options.case_sensitive
            }
            FindToggle::WholeWord => self.find.options.whole_word = !self.find.options.whole_word,
            FindToggle::Regex => self.find.options.regex = !self.find.options.regex,
        }
        self.find.notice = None;
        self.run_find(true, true, cx);
    }

    pub fn toggle_find_in_selection(&mut self, cx: &mut Context<Self>) {
        if self.find.in_selection {
            self.find.scope = None;
            self.find.in_selection = false;
            self.find.notice = None;
            self.run_find(true, true, cx);
            return;
        }
        let current = self.find_selection_abs();
        let range = if current.is_some() && current != self.find.last_find_selection {
            current
        } else {
            self.find.replaced
        };
        match range {
            Some((start, end)) if start < end => {
                self.find.scope = Some((start, end));
                self.find.in_selection = true;
                self.find.notice = None;
            }
            _ => {
                self.find.scope = None;
                self.find.in_selection = false;
                self.find.notice = Some("No selection");
            }
        }
        self.run_find(true, true, cx);
    }

    fn handle_find_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let lower = key.to_ascii_lowercase();
        let mods = event.keystroke.modifiers;
        if mods.alt && !mods.control && !mods.shift && mods.platform == cfg!(target_os = "macos") {
            let letter = if lower.len() == 1 {
                lower.clone()
            } else {
                event
                    .keystroke
                    .key_char
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase()
            };
            match letter.as_str() {
                "c" => {
                    self.toggle_find_option(FindToggle::CaseSensitive, cx);
                    return;
                }
                "w" => {
                    self.toggle_find_option(FindToggle::WholeWord, cx);
                    return;
                }
                "r" => {
                    self.toggle_find_option(FindToggle::Regex, cx);
                    return;
                }
                "l" => {
                    self.toggle_find_in_selection(cx);
                    return;
                }
                _ => {}
            }
        }
        if key == "escape" && !mods.modified() {
            self.close_find(cx);
            return;
        }
        if key == "enter" && !mods.control && !mods.alt && !mods.platform {
            self.run_find(!mods.shift, false, cx);
            return;
        }
        if let Some(action) = self.settings.shortcuts.match_shortcut(key, &mods) {
            match action {
                crate::shortcuts::AppShortcut::Find => {
                    self.find.select_query = true;
                    cx.notify();
                    return;
                }
                crate::shortcuts::AppShortcut::FindNext => {
                    self.find_step(true, cx);
                    return;
                }
                _ => {}
            }
        }
        let primary = if cfg!(target_os = "macos") {
            mods.platform && !mods.control
        } else {
            mods.control && !mods.platform
        };
        if primary && !mods.alt && !mods.shift && key.eq_ignore_ascii_case("a") {
            self.find.select_query = true;
            cx.notify();
            return;
        }
        if primary && !mods.alt && !mods.shift && key.eq_ignore_ascii_case("v") {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                let single: String = text
                    .chars()
                    .filter(|ch| *ch != '\r' && *ch != '\n' && !ch.is_control())
                    .collect();
                if !single.is_empty() {
                    if self.find.select_query {
                        self.find.query.clear();
                        self.find.select_query = false;
                    }
                    self.find.query.insert(&single);
                    self.find.notice = None;
                    self.run_find(true, true, cx);
                }
            }
            return;
        }
        if mods.control || mods.platform || mods.alt {
            return;
        }
        match key {
            "backspace" => {
                if self.find.select_query {
                    self.find.query.clear();
                    self.find.select_query = false;
                } else {
                    self.find.query.backspace();
                }
                self.find.notice = None;
                self.run_find(true, true, cx);
                return;
            }
            "delete" => {
                if self.find.select_query {
                    self.find.query.clear();
                    self.find.select_query = false;
                } else {
                    self.find.query.delete();
                }
                self.find.notice = None;
                self.run_find(true, true, cx);
                return;
            }
            "left" | "arrowleft" => {
                self.find.select_query = false;
                self.find.query.left();
                cx.notify();
                return;
            }
            "right" | "arrowright" => {
                self.find.select_query = false;
                self.find.query.right();
                cx.notify();
                return;
            }
            "home" => {
                self.find.select_query = false;
                self.find.query.home();
                cx.notify();
                return;
            }
            "end" => {
                self.find.select_query = false;
                self.find.query.end();
                cx.notify();
                return;
            }
            _ => {}
        }
        if let Some(ch) = event.keystroke.key_char.as_deref()
            && !ch.is_empty()
            && !ch.chars().any(|c| c.is_control())
        {
            if self.find.select_query {
                self.find.query.clear();
                self.find.select_query = false;
            }
            self.find.query.insert(ch);
            self.find.notice = None;
            self.run_find(true, true, cx);
            return;
        }
        cx.notify();
    }

    pub fn open_find(&mut self, cx: &mut Context<Self>) {
        if self.active_session().is_none() || self.active_is_file_session() {
            return;
        }
        if self.find.open {
            let selected = self.find_selection_text();
            if !selected.is_empty() && selected != self.find.query.value {
                self.find.query = EditableText::new(selected);
                self.find.select_query = false;
                self.find.notice = None;
                self.focus_kind = FocusKind::Find;
                self.run_find(true, true, cx);
            } else {
                self.find.select_query = true;
                self.focus_kind = FocusKind::Find;
                cx.notify();
            }
            return;
        }
        let seed = self.find_selection_text();
        self.find.query = EditableText::new(seed.clone());
        self.reset_find_search();
        self.find.select_query = false;
        self.find.open = true;
        self.focus_kind = FocusKind::Find;
        if seed.is_empty() {
            cx.notify();
        } else {
            self.run_find(true, true, cx);
        }
    }

    pub fn close_find(&mut self, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.refresh_gen = self.find.refresh_gen.wrapping_add(1);
        self.find.refresh_pending = false;
        self.find.refresh_dirty = false;
        self.reset_find_search();
        self.focus_kind = FocusKind::Terminal;
        cx.notify();
    }

    pub fn session_history_host(&self, session_id: &str) -> String {
        self.sessions
            .get(session_id)
            .map(|session| {
                format!(
                    "{}:{}",
                    session.protocol_label().to_lowercase(),
                    session.address()
                )
            })
            .unwrap_or_default()
    }

    pub(crate) fn refresh_suggestions(&mut self, session_id: &str) {
        if !self.settings.suggestions_enabled {
            if let Some(session) = self.sessions.get_mut(session_id) {
                session.suggestions.clear();
                session.suggestion_index = -1;
            }
            return;
        }
        let host = self.session_history_host(session_id);
        let Some(session) = self.sessions.get(session_id) else {
            return;
        };
        let input = session.input_buffer.clone();
        if input.is_empty() || input == session.dismissed_input {
            if let Some(session) = self.sessions.get_mut(session_id) {
                session.suggestions.clear();
                session.suggestion_index = -1;
            }
            return;
        }
        let candidates = self.command_history.suggest(&input, &host);
        if let Some(session) = self.sessions.get_mut(session_id) {
            let changed = session.suggestions.len() != candidates.len()
                || session
                    .suggestions
                    .iter()
                    .zip(candidates.iter())
                    .any(|(old, new)| old.command != new.command);
            session.suggestions = candidates;
            if changed {
                session.suggestion_index = -1;
            } else if session.suggestion_index as usize >= session.suggestions.len() {
                session.suggestion_index = session.suggestions.len() as i32 - 1;
            }
        }
    }

    pub fn accept_suggestion(&mut self, session_id: &str, index: usize, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get(session_id) else {
            return;
        };
        let Some(candidate) = session.suggestions.get(index).cloned() else {
            return;
        };
        let input = session.input_buffer.clone();
        let control_h = session
            .profile
            .backspace
            .as_deref()
            .unwrap_or(self.settings.default_backspace.as_str())
            == "controlH";
        let erase = if control_h { "\x08" } else { "\x7f" };
        let data = if let Some(rest) = candidate.command.strip_prefix(&input) {
            rest.to_string()
        } else {
            format!(
                "{}{}",
                erase.repeat(input.chars().count()),
                candidate.command
            )
        };
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.dismissed_input = candidate.command.clone();
            session.input_buffer = candidate.command;
            session.suggestions.clear();
            session.suggestion_index = -1;
        }
        if !data.is_empty()
            && let Err(error) = self.write_session_input(session_id, &data)
        {
            self.toast(error);
        }
        cx.notify();
    }

    pub fn dismiss_suggestions(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.dismissed_input = session.input_buffer.clone();
            session.suggestions.clear();
            session.suggestion_index = -1;
        }
        cx.notify();
    }

    pub fn remove_suggestion(&mut self, session_id: &str, index: usize, cx: &mut Context<Self>) {
        let Some(command) = self
            .sessions
            .get(session_id)
            .and_then(|session| session.suggestions.get(index))
            .map(|candidate| candidate.command.clone())
        else {
            return;
        };
        self.command_history.remove(&command);
        if let Err(error) = self.service.delete_command_history(&command) {
            self.toast(self.tr_args(
                "Could not delete command: {error}",
                &[("error", &error.to_string())],
            ));
        }
        self.refresh_suggestions(session_id);
        cx.notify();
    }

    fn handle_terminal_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        // Regular keys are delivered here; stopping propagation keeps the
        // platform from also reporting the same key through the IME handler.
        cx.stop_propagation();
        let Some(session_id) = self.active_session_id() else {
            return;
        };
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let state = self.sessions.get(&session_id).map(|s| s.state);
        if state == Some(ConnState::Closed) || state == Some(ConnState::Error) {
            if key == "enter" && !mods.modified() && !event.is_held {
                self.reconnect_session(&session_id, cx);
            }
            return;
        }
        if state != Some(ConnState::Connected) {
            return;
        }
        // A file transfer owns the byte stream; forwarding keystrokes in the
        // middle of a binary frame would corrupt it.
        if self
            .sessions
            .get(&session_id)
            .is_some_and(|session| session.is_transfer_active())
        {
            return;
        }
        let (popup_len, popup_index) = match self.sessions.get(&session_id) {
            Some(session) if !session.is_file_session() => {
                (session.suggestions.len(), session.suggestion_index)
            }
            _ => return,
        };
        // Shift+Delete (Shift+Backspace on macOS) forgets the selected row.
        if popup_index >= 0
            && mods.shift
            && !mods.control
            && !mods.alt
            && !mods.platform
            && (key == "delete" || (cfg!(target_os = "macos") && key == "backspace"))
        {
            self.remove_suggestion(&session_id, popup_index as usize, cx);
            return;
        }
        // IDE-style completion popup: passive until ↓ steps into the list.
        if popup_len > 0 && !mods.control && !mods.alt && !mods.platform && !mods.shift {
            if key == "escape" {
                self.dismiss_suggestions(&session_id, cx);
                return;
            }
            if key == "arrowdown" {
                if let Some(session) = self.sessions.get_mut(&session_id) {
                    session.suggestion_index =
                        (session.suggestion_index + 1).min(session.suggestions.len() as i32 - 1);
                }
                cx.notify();
                return;
            }
            if popup_index >= 0 {
                if key == "arrowup" {
                    if let Some(session) = self.sessions.get_mut(&session_id) {
                        session.suggestion_index = (session.suggestion_index - 1).max(-1);
                    }
                    cx.notify();
                    return;
                }
                if key == "enter" || key == "tab" {
                    self.accept_suggestion(&session_id, popup_index as usize, cx);
                    return;
                }
            }
        }
        // Shift+PageUp/PageDown walks the scrollback instead of paging the
        // program, the way xterm handles it.
        if mods.shift
            && !mods.control
            && !mods.alt
            && !mods.platform
            && (key == "pageup" || key == "pagedown")
        {
            let rows = self
                .sessions
                .get(&session_id)
                .map(|session| session.rows.max(1) as i32)
                .unwrap_or(1);
            let step = if key == "pageup" { rows } else { -rows };
            if let Some(session) = self.sessions.get_mut(&session_id)
                && let Some(term) = session.term.as_mut()
            {
                term.scroll(step);
                session.scrollback_len = term.total_scrollback();
            }
            cx.notify();
            return;
        }
        let default_backspace = self.settings.default_backspace.clone();
        let (app_cursor, backspace_control_h) = match self.sessions.get(&session_id) {
            Some(session) if !session.is_file_session() => {
                let Some(term) = session.term.as_ref() else {
                    return;
                };
                (
                    term.screen().application_cursor(),
                    session
                        .profile
                        .backspace
                        .as_deref()
                        .unwrap_or(default_backspace.as_str())
                        == "controlH",
                )
            }
            _ => return,
        };
        let Some(text) = terminal_key_bytes(
            key,
            mods,
            app_cursor,
            backspace_control_h,
            event.keystroke.key_char.as_deref(),
        ) else {
            return;
        };
        let mut submitted: Option<String> = None;
        let mut input_changed = false;
        self.note_ai_activity(&session_id, cx);
        if let Some(session) = self.sessions.get_mut(&session_id) {
            if let Some(term) = session.term.as_mut() {
                term.scroll_to_bottom();
            }
            if text == "\r" {
                if session.ai_session {
                    // The agentic CLI owns Enter; it is not a shell command.
                    session.input_buffer.clear();
                    session.suggestions.clear();
                    session.suggestion_index = -1;
                    session.dismissed_input.clear();
                    input_changed = false;
                } else {
                    // Read the command back out of the buffer rather than the
                    // keystroke mirror, so shell editing (Tab completion, ^U,
                    // cursor moves) is captured as it really was typed.
                    let buffer = std::mem::take(&mut session.input_buffer);
                    let from_buffer = if session.input_stale {
                        None
                    } else {
                        session
                            .term
                            .as_ref()
                            .and_then(|term| term.cursor_logical_line())
                            .map(|line| {
                                let anchor = session.input_anchor.unwrap_or(0);
                                let typed: String = line.chars().skip(anchor).collect();
                                typed.trim_end().to_string()
                            })
                            .filter(|typed| !typed.is_empty())
                    };
                    let command = from_buffer
                        .unwrap_or_else(|| buffer.trim_end().to_string())
                        .to_string();
                    if !command.is_empty()
                        && !command.starts_with(' ')
                        && command.chars().count() <= 500
                    {
                        submitted = Some(command.clone());
                        session.begin_command(Some(&command));
                    } else {
                        session.begin_command(None);
                    }
                    session.input_anchor = None;
                    session.input_stale = false;
                    session.suggestions.clear();
                    session.suggestion_index = -1;
                    session.dismissed_input.clear();
                    input_changed = false;
                }
            } else if text == "\x03" {
                session.input_buffer.clear();
                session.input_anchor = None;
                session.input_stale = false;
                session.suggestions.clear();
                session.suggestion_index = -1;
                input_changed = false;
            } else if text.contains('\n') || text.contains('\r') {
                session.input_buffer.clear();
                session.suggestions.clear();
                session.suggestion_index = -1;
                if !session.ai_session {
                    session.begin_command(None);
                }
                input_changed = false;
            } else if text == "\x7f" || text == "\x08" {
                session.input_buffer.pop();
                input_changed = true;
            } else if text.starts_with('\x1b') || text == "\t" {
                // Cursor movement and Tab completion rewrite the line in ways
                // the mirror cannot follow; keep the popup honest and let the
                // buffer decide when Enter arrives.
                session.input_stale = true;
                session.suggestions.clear();
                session.suggestion_index = -1;
                input_changed = false;
            } else if text
                .chars()
                .any(|ch| ch.is_control() && ch != '\x7f' && ch != '\x08')
            {
                // ^U, ^W, ^A and friends move or kill text inside the line.
                session.input_stale = true;
                session.suggestions.clear();
                session.suggestion_index = -1;
                input_changed = false;
            } else {
                if session.input_buffer.is_empty() && session.input_anchor.is_none() {
                    session.input_anchor = session
                        .term
                        .as_ref()
                        .and_then(|term| term.cursor_logical_line())
                        .map(|line| line.chars().count());
                }
                for ch in text.chars() {
                    if !ch.is_control() {
                        session.input_buffer.push(ch);
                    }
                }
                input_changed = true;
            }
        }
        if let Some(command) = submitted
            && self.settings.suggestions_enabled
        {
            let host = self.session_history_host(&session_id);
            let now = chrono::Utc::now().timestamp_millis();
            self.command_history.record(&command, &host, now);
            let service = self.service.clone();
            runtime().spawn(async move {
                if let Err(error) = service.record_command(&command, &host) {
                    edgeterm_core::log_error!(
                        "EdgeTerm: could not record command history: {error}"
                    );
                }
            });
        }
        if input_changed {
            self.refresh_suggestions(&session_id);
        }
        if let Err(error) = self.write_session_input(&session_id, &text) {
            self.toast(error);
        }
    }

    // --- shortcuts / menu actions -------------------------------------------

    pub fn perform_app_shortcut(
        &mut self,
        action: crate::shortcuts::AppShortcut,
        cx: &mut Context<Self>,
    ) {
        use crate::shortcuts::AppShortcut as S;
        match action {
            S::NewSession => self.request_new_session(cx),
            S::CloseSession => {
                if let Some(id) = self.active_session_id() {
                    self.request_close_session(&id, cx);
                }
            }
            S::Find => self.open_find(cx),
            S::FindNext => self.trigger_find_next(cx),
            S::Clear => self.clear_active_terminal(cx),
            S::RevealCwd => self.reveal_cwd(cx),
            S::PrevTab => self.cycle_tab(false, cx),
            S::NextTab => self.cycle_tab(true, cx),
            S::SplitRight => self.split_active(SplitDir::Row, cx),
            S::SplitDown => self.split_active(SplitDir::Column, cx),
            S::PrevPane => self.cycle_pane(false),
            S::NextPane => self.cycle_pane(true),
            S::Copy => {
                self.copy_selection(cx);
            }
            S::Paste => self.paste_clipboard(cx),
            S::SelectAll => self.select_all(cx),
            S::PanelSessions => self.toggle_panel(SidePanel::Sessions, cx),
            S::PanelFiler => self.toggle_panel(SidePanel::Filer, cx),
            S::PanelSender => self.toggle_panel(SidePanel::Sender, cx),
            S::PanelMonitor => self.toggle_panel(SidePanel::Monitor, cx),
            S::Tab(n) => self.select_tab_number(n, cx),
        }
        cx.notify();
    }

    pub fn perform_menu_action(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.open_submenu = None;
        match action {
            MenuAction::NewSession => self.request_new_session(cx),
            MenuAction::ImportSshConfig => self.open_input_dialog_ssh_config(cx),
            MenuAction::ExportSessions => self.open_input_export(ExportKind::Sessions, cx),
            MenuAction::ImportSessions => self.open_input_export(ExportKind::ImportSessions, cx),
            MenuAction::ExportSettings => self.open_input_export(ExportKind::Settings, cx),
            MenuAction::ImportSettings => self.open_input_export(ExportKind::ImportSettings, cx),
            MenuAction::Settings => self.open_display_settings(cx),
            MenuAction::Shortcuts => self.open_shortcuts_dialog(cx),
            MenuAction::Copy => {
                self.copy_selection(cx);
            }
            MenuAction::Paste => self.paste_clipboard(cx),
            MenuAction::SelectAll => self.select_all(cx),
            MenuAction::ToggleCopyOnSelect => {
                self.settings.copy_on_select = !self.settings.copy_on_select;
                self.save_settings();
            }
            MenuAction::TogglePasteWarning => {
                self.settings.paste_warning = !self.settings.paste_warning;
                self.save_settings();
            }
            MenuAction::ProgramClipboard(mode) => {
                self.settings.program_clipboard = mode.to_string();
                self.save_settings();
            }
            MenuAction::ToggleSuggestions => {
                self.settings.suggestions_enabled = !self.settings.suggestions_enabled;
                self.save_settings();
                if self.settings.suggestions_enabled {
                    if let Some(session_id) = self.active_session_id() {
                        self.refresh_suggestions(&session_id);
                    }
                } else {
                    for session in self.sessions.values_mut() {
                        session.suggestions.clear();
                        session.suggestion_index = -1;
                    }
                }
            }
            MenuAction::ClearBuffer => self.clear_active_terminal(cx),
            MenuAction::ClearHistory => {
                self.dialog = Some(Dialog::ConfirmClearHistory);
                self.focus_kind = FocusKind::Dialog;
            }
            MenuAction::Find => self.open_find(cx),
            MenuAction::FindNext => self.trigger_find_next(cx),
            MenuAction::ToggleSessionsPanel => self.toggle_panel(SidePanel::Sessions, cx),
            MenuAction::ToggleFilerPanel => self.toggle_panel(SidePanel::Filer, cx),
            MenuAction::ToggleSenderPanel => self.toggle_panel(SidePanel::Sender, cx),
            MenuAction::ToggleMonitorPanel => self.toggle_panel(SidePanel::Monitor, cx),
            MenuAction::SplitRight => self.split_active(SplitDir::Row, cx),
            MenuAction::SplitDown => self.split_active(SplitDir::Column, cx),
            MenuAction::RevealCwd => self.reveal_cwd(cx),
            MenuAction::Theme(mode) => self.set_theme(mode),
            MenuAction::Language(lang) => {
                self.set_language(lang, cx);
            }
            MenuAction::ToggleQuitConfirm => {
                self.settings.quit_confirm = !self.settings.quit_confirm;
                self.save_settings();
            }
            MenuAction::RightClick(mode) => {
                self.settings.right_click = mode.to_string();
                self.save_settings();
            }
            MenuAction::Gutter(mode) => {
                match mode {
                    GutterMode::Both => {
                        self.settings.show_timestamps = true;
                        self.settings.show_line_numbers = true;
                    }
                    GutterMode::Line => {
                        self.settings.show_timestamps = false;
                        self.settings.show_line_numbers = true;
                    }
                    GutterMode::Time => {
                        self.settings.show_timestamps = true;
                        self.settings.show_line_numbers = false;
                    }
                    GutterMode::Off => {
                        self.settings.show_timestamps = false;
                        self.settings.show_line_numbers = false;
                    }
                }
                self.save_settings();
            }
            MenuAction::About => {
                self.dialog = Some(Dialog::About);
                self.focus_kind = FocusKind::Dialog;
            }
            MenuAction::Reconnect => {
                if let Some(id) = self.active_session_id() {
                    self.reconnect_session(&id, cx);
                }
            }
            MenuAction::Disconnect => {
                if let Some(id) = self.active_session_id() {
                    self.disconnect_session(&id, cx);
                }
            }
            MenuAction::CloseSession => {
                if let Some(id) = self.active_session_id() {
                    self.request_close_session(&id, cx);
                }
            }
            MenuAction::PrevTab => self.cycle_tab(false, cx),
            MenuAction::NextTab => self.cycle_tab(true, cx),
            MenuAction::PrevPane => self.cycle_pane(false),
            MenuAction::NextPane => self.cycle_pane(true),
            MenuAction::ResetPanelLayout => {
                self.reset_panel_layout(cx);
            }
            MenuAction::MovePanel(panel, dock) => {
                self.move_panel_to_dock(panel, dock, None, cx);
            }
            MenuAction::XmodemSend(block_size) => {
                let Some(session_id) = self.active_session_id() else {
                    self.toast("No active terminal session");
                    return;
                };
                // While tmux control mode owns the byte stream there is no
                // clean path for a byte-level transfer; the baseline points at
                // SFTP instead of corrupting the pane.
                if self
                    .sessions
                    .get(&session_id)
                    .and_then(|session| session.tmux.as_ref())
                    .is_some_and(|tmux| tmux.visible)
                {
                    self.toast("Use SFTP for file transfers while tmux integration is active.");
                    return;
                }
                let Some(controller) = self
                    .sessions
                    .get(&session_id)
                    .map(|session| session.xmodem.clone())
                else {
                    return;
                };
                let label = if block_size == 1024 {
                    "XMODEM-1K"
                } else {
                    "XMODEM"
                };
                if !controller.begin(label) {
                    return;
                }
                let title = self.tr_args("Send via {protocol}", &[("protocol", label)]);
                self.open_input_dialog(
                    title,
                    vec![InputField {
                        key: "path".into(),
                        label: self.tr("File").to_string(),
                        secret: false,
                    }],
                    InputAction::XmodemSend {
                        session_id,
                        block_size,
                    },
                    Vec::new(),
                    cx,
                );
            }
            MenuAction::XmodemReceive => {
                let Some(session_id) = self.active_session_id() else {
                    self.toast("No active terminal session");
                    return;
                };
                // While tmux control mode owns the byte stream there is no
                // clean path for a byte-level transfer; the baseline points at
                // SFTP instead of corrupting the pane.
                if self
                    .sessions
                    .get(&session_id)
                    .and_then(|session| session.tmux.as_ref())
                    .is_some_and(|tmux| tmux.visible)
                {
                    self.toast("Use SFTP for file transfers while tmux integration is active.");
                    return;
                }
                let Some(controller) = self
                    .sessions
                    .get(&session_id)
                    .map(|session| session.xmodem.clone())
                else {
                    return;
                };
                if !controller.begin("XMODEM") {
                    return;
                }
                let title = self.tr_args("Receive via {protocol}", &[("protocol", "XMODEM")]);
                self.open_input_dialog(
                    title,
                    vec![InputField {
                        key: "path".into(),
                        label: self.tr("File").to_string(),
                        secret: false,
                    }],
                    InputAction::XmodemReceive { session_id },
                    vec![("path".into(), default_file_path("xmodem.bin"))],
                    cx,
                );
            }
            MenuAction::CancelTransfer => {
                if let Some(session) = self.active_session_mut()
                    && !session.xmodem.cancel()
                {
                    session.zmodem.cancel();
                }
            }
            MenuAction::Tutorial => {
                const TUTORIAL_URL: &str = "https://miskin-lee.github.io/EdgeTerm/tutorial.html";
                if let Err(error) = self.service.open_local_path(TUTORIAL_URL) {
                    self.toast(self.tr_args(
                        "Cannot open tutorial: {error}",
                        &[("error", &error.to_string())],
                    ));
                }
            }
            MenuAction::CheckUpdates => self.start_update_check(true, cx),
            MenuAction::RestoreDefaultSettings => self.request_reset_settings(cx),
        }
        cx.notify();
    }

    pub fn set_theme(&mut self, mode: ThemeMode) {
        self.settings.theme = mode;
        self.save_settings();
        if let Err(error) = self.service.save_startup_theme(core_theme(mode)) {
            edgeterm_core::log_error!("EdgeTerm: could not save the startup theme: {error}");
        }
    }

    pub fn reset_panel_layout(&mut self, cx: &mut Context<Self>) {
        // React's resetPanelLayout restores the dock placement only; panel
        // visibility and the persisted widths stay as the user left them.
        self.settings.panel_docks = PanelDocks::default();
        self.save_settings();
        self.refresh_terminal_sizes(cx);
    }

    pub fn move_panel_to_dock(
        &mut self,
        panel: PanelName,
        dock: DockSlot,
        before: Option<PanelName>,
        cx: &mut Context<Self>,
    ) {
        self.settings.panel_docks.move_panel(panel, dock, before);
        // Moving a hidden panel makes it visible, matching React's movePanel.
        if !self.settings.panel_visible(panel) {
            self.settings.set_panel_visible(panel, true);
        }
        self.save_settings();
        self.refresh_terminal_sizes(cx);
        cx.notify();
    }

    pub fn toggle_panel(&mut self, panel: SidePanel, cx: &mut Context<Self>) {
        let panel_name = panel.panel_name();
        let next = !self.settings.panel_visible(panel_name);
        self.settings.set_panel_visible(panel_name, next);
        self.save_settings();
        self.refresh_terminal_sizes(cx);
        cx.notify();
    }

    pub fn request_quit(&mut self, cx: &mut Context<Self>) {
        let active = self
            .sessions
            .values()
            .any(|s| matches!(s.state, ConnState::Connecting | ConnState::Connected));
        if self.settings.quit_confirm && active {
            self.dialog = Some(Dialog::ConfirmQuit);
            self.focus_kind = FocusKind::Dialog;
            cx.notify();
        } else {
            self.quit_now(cx);
        }
    }

    pub fn quit_now(&mut self, cx: &mut Context<Self>) {
        self.quitting = true;
        self.dialog = None;
        let ids: Vec<String> = self.sessions.keys().cloned().collect();
        for id in &ids {
            if let Err(error) = self.service.close_session(id, true) {
                edgeterm_core::log_error!("EdgeTerm: could not close session {id}: {error}");
            }
        }
        self.sessions.clear();
        // Store and settings writes are queued on background writer threads;
        // wait for them before the process exits.
        self.service.store.flush();
        crate::settings::Settings::flush();
        cx.quit();
    }

    // --- terminal actions ---------------------------------------------------

    /// Copies the active selection, including the scrollback when "Select All"
    /// is in effect, and reports whether anything was copied.
    pub fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        // Inside the tmux workspace the visible text belongs to the active
        // pane, not the base terminal.
        if let Some(session) = self.active_session_mut()
            && let Some(tmux) = session.tmux.as_mut()
            && tmux.visible
            && let Some(pane) = tmux
                .active_pane
                .as_ref()
                .and_then(|id| tmux.panes.get_mut(id))
        {
            let text = pane.view.selection_text(pane.selection);
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                return true;
            }
        }
        let Some(session) = self.active_session_mut() else {
            return false;
        };
        let Some(term) = session.term.as_mut() else {
            return false;
        };
        let text = term.selection_text(session.selection);
        if text.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.active_session_mut() else {
            return;
        };
        if session.tmux.as_ref().is_some_and(|tmux| tmux.visible) {
            let mut selected = false;
            if let Some(tmux) = session.tmux.as_mut()
                && let Some(pane) = tmux
                    .active_pane
                    .as_deref()
                    .and_then(|pane_id| tmux.panes.get_mut(pane_id))
            {
                let (_, total_rows) = pane.view.buffer_metrics();
                let cols = pane.view.cols.saturating_sub(1);
                let last = total_rows.saturating_sub(1);
                pane.selection = Some(((0, 0), (last, cols)));
                pane.drag_anchor = None;
                selected = true;
            }
            if selected {
                session.selection = None;
                cx.notify();
                return;
            }
        }
        let cols = session.term.as_ref().map(|term| term.cols).unwrap_or(1);
        let rows = session.scrollback_len + session.rows as usize;
        session.selection = Some(((0, 0), (rows.saturating_sub(1), cols.saturating_sub(1))));
        session.drag_anchor = None;
        cx.notify();
    }

    pub fn clear_active_terminal(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.active_session_mut()
            && let Some(term) = session.term.as_mut()
        {
            term.clear();
            session.selection = None;
            session.scrollback_len = 0;
        }
        if self.find.open {
            self.run_find(true, true, cx);
        }
        cx.notify();
    }

    pub fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id() else {
            return;
        };
        if self.active_is_file_session() {
            return;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        self.paste_text(session_id, text, false, cx);
    }

    pub fn paste_text(
        &mut self,
        session_id: String,
        text: String,
        bypass_warning: bool,
        cx: &mut Context<Self>,
    ) {
        let dangerous = has_unsafe_controls(&text);
        let warn_normal =
            self.settings.paste_warning && (multiline(&text) || text.chars().count() > 2048);
        if !bypass_warning && (dangerous || warn_normal) {
            self.paste_warning_remember = false;
            self.dialog = Some(Dialog::PasteWarning { session_id, text });
            self.focus_kind = FocusKind::Dialog;
            cx.notify();
            return;
        }
        if !self.sessions.get(&session_id).is_some_and(|session| {
            session.state == ConnState::Connected && !session.is_transfer_active()
        }) {
            return;
        }
        self.note_ai_activity(&session_id, cx);
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return;
        };
        let bracketed = session
            .term
            .as_ref()
            .map(|t| t.screen().bracketed_paste())
            .unwrap_or(false);
        let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
        let payload = if bracketed {
            format!("\x1b[200~{normalized}\x1b[201~")
        } else {
            normalized
        };
        if let Some(term) = session.term.as_mut() {
            term.scroll_to_bottom();
        }
        if let Err(error) = self.write_session_input(&session_id, &payload) {
            self.toast(error);
        }
        self.focus_kind = FocusKind::Terminal;
        cx.notify();
    }

    /// A program's OSC 52 write. In "ask" mode the first one of the session
    /// waits for the user; "allow" and a session the user already allowed
    /// write straight away, "deny" drops it.
    pub fn program_clipboard_write(
        &mut self,
        session_id: &str,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if self.settings.program_clipboard == "deny" {
            return;
        }
        let allowed = self
            .sessions
            .get(session_id)
            .map(|session| session.program_clipboard_allowed)
            .unwrap_or(false);
        if self.settings.program_clipboard == "allow" || allowed {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        } else {
            self.clipboard_prompt = Some(ClipboardPrompt {
                session_id: session_id.to_string(),
                text,
                always: false,
            });
            self.focus_kind = FocusKind::Dialog;
            cx.notify();
        }
    }

    /// The user said yes to this session's program setting the clipboard:
    /// writes the text that asked and lets later writes through without
    /// asking again, since a program that copies once copies on every
    /// selection.
    pub fn allow_clipboard_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.clipboard_prompt.take() else {
            return;
        };
        if prompt.always {
            self.settings.program_clipboard = "allow".into();
            self.save_settings();
        }
        if let Some(session) = self.sessions.get_mut(&prompt.session_id) {
            session.program_clipboard_allowed = true;
            cx.write_to_clipboard(ClipboardItem::new_string(prompt.text));
        }
        if self.dialog.is_none() {
            self.focus_kind = FocusKind::Terminal;
        }
        cx.notify();
    }

    pub fn deny_clipboard_prompt(&mut self, cx: &mut Context<Self>) {
        if self.clipboard_prompt.take().is_none() {
            return;
        }
        if self.dialog.is_none() {
            self.focus_kind = FocusKind::Terminal;
        }
        cx.notify();
    }

    pub fn reveal_cwd(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id() else {
            return;
        };
        let Some(session) = self.sessions.get(&session_id) else {
            return;
        };
        if session.state != ConnState::Connected {
            return;
        }
        if !matches!(session.profile.kind, SessionKind::Local | SessionKind::Ssh) {
            return;
        }
        let remote_capable = session.profile.kind == SessionKind::Ssh;
        // An SSH session with auto-SFTP off has no remote pane to reveal it in.
        if remote_capable && !session.supports_remote_files() {
            return;
        }
        let reported = session.reported_cwd.clone();
        // The tmux active pane knows its own current path; prefer it over both
        // OSC reports and the backend lookup, like the reference does.
        if let Some(tmux) = session
            .tmux
            .as_ref()
            .filter(|tmux| tmux.visible && tmux.connected)
            && let Some(pane) = tmux.active_pane.as_deref()
            && let Some(rx) = tmux.request_pane_cwd(pane)
        {
            let sid = session_id.clone();
            cx.spawn(async move |this, cx| {
                let path = rx.await.ok().flatten();
                let _ = this.update(cx, |app, cx| {
                    match path {
                        Some(path) => {
                            let path = if remote_capable {
                                path
                            } else {
                                local_path_from_url_path(&path)
                            };
                            app.apply_reveal_cwd(&sid, path, remote_capable, cx);
                        }
                        None => {
                            let message = app.tr("Cannot find working directory").to_string();
                            app.toast(message);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        // An SSH shell's own OSC report wins: exact even inside sudo or a
        // nested shell, and needing no server round trip.
        if remote_capable && let Some(cwd) = reported {
            self.apply_reveal_cwd(&session_id, cwd.path, true, cx);
            return;
        }
        let service = self.service.clone();
        let sid = session_id.clone();
        let handle = runtime().spawn(async move { service.session_cwd(&sid).await });
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |app, cx| {
                let path = match result {
                    Ok(Ok(path)) => Some(path),
                    _ => reported
                        .as_ref()
                        .map(|cwd| local_path_from_url_path(&cwd.path)),
                };
                match path {
                    Some(path) => app.apply_reveal_cwd(&session_id, path, remote_capable, cx),
                    None => app.toast("Cannot find working directory".to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_reveal_cwd(
        &mut self,
        session_id: &str,
        path: String,
        remote: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.last_cwd = Some(path.clone());
        }
        self.settings.show_filer_panel = true;
        self.save_settings();
        if remote {
            self.filer.show_local = false;
            self.filer.remote_session = Some(session_id.to_string());
            self.load_remote_browser(SideRef::FilerRemote, Some(path), cx);
        } else {
            self.filer.show_local = true;
            self.load_local_browser(SideRef::FilerLocal, path, cx);
        }
        self.refresh_terminal_sizes(cx);
    }

    pub fn open_terminal_context_menu(
        &mut self,
        session_id: String,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let has_selection = self
            .sessions
            .get(&session_id)
            .map(|s| {
                s.selection.is_some()
                    || s.tmux
                        .as_ref()
                        .filter(|tmux| tmux.visible)
                        .and_then(|tmux| {
                            tmux.active_pane
                                .as_ref()
                                .and_then(|pane_id| tmux.panes.get(pane_id))
                        })
                        .is_some_and(|pane| pane.selection.is_some())
            })
            .unwrap_or(false);
        let labels = (
            self.tr("Copy").to_string(),
            self.tr("Paste").to_string(),
            self.tr("Select All").to_string(),
            self.tr("Clear Buffer").to_string(),
            self.tr("Reveal Working Directory").to_string(),
            self.tr("Close Session").to_string(),
            self.tr("Split Right").to_string(),
            self.tr("Split Down").to_string(),
        );
        let copy_key = self.settings.shortcuts.label("copy");
        let paste_key = self.settings.shortcuts.label("paste");
        self.activate_tab(&session_id, cx);
        self.context_menu = Some(ContextMenu {
            x,
            y,
            items: vec![
                ContextItem {
                    label: labels.0,
                    shortcut: Some(copy_key),
                    disabled: !has_selection,
                    action: ContextAction::Copy,

                    separator: false,
                    checked: None,
                    mark: None,
                    children: Vec::new(),
                    indent: 0,
                    ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
                },
                ContextItem {
                    label: labels.1,
                    shortcut: Some(paste_key),
                    disabled: false,
                    action: ContextAction::Paste,

                    separator: false,
                    checked: None,
                    mark: None,
                    children: Vec::new(),
                    indent: 0,
                    ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
                },
                ContextItem {
                    label: labels.2,
                    shortcut: Some(self.settings.shortcuts.label("selectAll")),
                    disabled: false,
                    action: ContextAction::SelectAll,

                    separator: false,
                    checked: None,
                    mark: None,
                    children: Vec::new(),
                    indent: 0,
                    ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
                },
                ContextItem {
                    label: labels.3,
                    shortcut: Some(self.settings.shortcuts.label("clear")),
                    disabled: false,
                    action: ContextAction::ClearBuffer,

                    separator: false,
                    checked: None,
                    mark: None,
                    children: Vec::new(),
                    indent: 0,
                    ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
                },
                ContextItem {
                    label: labels.4,
                    shortcut: Some(self.settings.shortcuts.label("revealCwd")),
                    disabled: false,
                    action: ContextAction::RevealCwd,

                    separator: false,
                    checked: None,
                    mark: None,
                    children: Vec::new(),
                    indent: 0,
                    ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
                },
                ContextItem {
                    label: labels.5,
                    shortcut: Some(self.settings.shortcuts.label("closeSession")),
                    disabled: false,
                    action: ContextAction::CloseSession,

                    separator: false,
                    checked: None,
                    mark: None,
                    children: Vec::new(),
                    indent: 0,
                    ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
                },
                ContextItem {
                    label: labels.6,
                    shortcut: Some(self.settings.shortcuts.label("splitRight")),
                    disabled: false,
                    action: ContextAction::SplitRight,

                    separator: false,
                    checked: None,
                    mark: None,
                    children: Vec::new(),
                    indent: 0,
                    ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
                },
                ContextItem {
                    label: labels.7,
                    shortcut: Some(self.settings.shortcuts.label("splitDown")),
                    disabled: false,
                    action: ContextAction::SplitDown,

                    separator: false,
                    checked: None,
                    mark: None,
                    children: Vec::new(),
                    indent: 0,
                    ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
                },
            ],
            align_right: false,
        });
        cx.notify();
    }

    pub fn perform_context_action(&mut self, action: ContextAction, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.context_submenu = None;
        match action {
            ContextAction::Copy => {
                self.copy_selection(cx);
            }
            ContextAction::Paste => self.paste_clipboard(cx),
            ContextAction::SelectAll => self.select_all(cx),
            ContextAction::ClearBuffer => self.clear_active_terminal(cx),
            ContextAction::RevealCwd => self.reveal_cwd(cx),
            ContextAction::CloseSession => {
                if let Some(id) = self.active_session_id() {
                    self.request_close_session(&id, cx);
                }
            }
            ContextAction::CloseTabs(ids) => self.request_close_tabs(&ids, cx),
            ContextAction::SaveSessionTab(id) => self.open_save_tab_dialog(&id, cx),
            ContextAction::SplitRight => self.split_active(SplitDir::Row, cx),
            ContextAction::SplitDown => self.split_active(SplitDir::Column, cx),
            ContextAction::DuplicateTab(id) => self.duplicate_tab(&id, cx),
            ContextAction::SplitTab(id, direction) => self.split_tab(&id, direction, cx),
            ContextAction::ActivateTab(id) => self.activate_tab(&id, cx),
            ContextAction::SenderEdit(id) => {
                self.edit_saved_command(&id, cx);
            }
            ContextAction::SenderDelete(id) => {
                self.delete_saved_command(&id, cx);
            }
            ContextAction::SenderColor(id, color) => {
                self.set_saved_command_color(&id, color, cx);
            }
            ContextAction::SenderEnding(id, ending) => {
                self.set_saved_command_ending(&id, ending, cx);
            }
            ContextAction::SenderScope(id, scope) => {
                self.set_saved_command_scope(&id, scope, cx);
            }
            ContextAction::SenderRepeat(id) => {
                self.repeat_saved_command(&id, cx);
            }
            ContextAction::SenderSaveWithScope(scope) => {
                self.save_sender_command_with_scope(scope, cx);
            }
            ContextAction::SenderSetEnding(ending) => {
                self.set_sender_ending(ending, cx);
            }
            ContextAction::SenderSetTarget(target_all) => {
                self.set_sender_target(target_all, cx);
            }
            ContextAction::OpenLocalShell => self.open_quick_local_shell(cx),
            ContextAction::ProfileConnect(id) => self.open_profile_by_id(&id, cx),
            ContextAction::ProfileEdit(id) => self.edit_profile(&id, cx),
            ContextAction::ProfileDuplicate(id) => self.duplicate_profile(&id, cx),
            ContextAction::ProfileDelete(id) => self.request_delete_profile(&id, cx),
            ContextAction::ProfileMove(id, group) => self.move_profile_to_group(&id, group, cx),
            ContextAction::GroupEdit(id) => {
                if let Some(group) = self.groups.iter().find(|g| g.id == id).cloned() {
                    self.open_group_name_dialog(
                        group.kind,
                        group.parent_id.clone(),
                        Some(group.id.clone()),
                        Some(group.name.clone()),
                        cx,
                    );
                }
            }
            ContextAction::GroupDelete(id) => self.request_delete_group(&id, cx),
            ContextAction::GroupNewProfile(id) => {
                if let Some(group) = self.groups.iter().find(|g| g.id == id).cloned() {
                    self.open_session_dialog(None, group.kind, Some(group.id), cx);
                }
            }
            ContextAction::GroupNewSubgroup(id) => {
                if let Some(group) = self.groups.iter().find(|g| g.id == id).cloned() {
                    self.open_group_name_dialog(group.kind, Some(group.id), None, None, cx);
                }
            }
            ContextAction::KindNewGroup(kind) => {
                self.open_group_name_dialog(kind, None, None, None, cx);
            }
            ContextAction::KindImportSshConfig => self.open_input_dialog_ssh_config(cx),
            ContextAction::FileOpen(side, item) => self.activate_file_entry(side, item, cx),
            ContextAction::FileRename(side) => self.rename_entry_prompt(side, cx),
            ContextAction::FileDelete(side) => self.delete_entry_prompt(side, cx),
            ContextAction::FileMkdir(side) => self.create_folder_prompt(side, cx),
            ContextAction::FileNewFile(side) => self.create_file_prompt(side, cx),
            ContextAction::FileRefresh(side) => self.refresh_side(side, cx),
            ContextAction::FileUp(side) => self.navigate_side_up(side, cx),
            ContextAction::FileHome(side) => self.navigate_side_home(side, cx),
            ContextAction::FileUpload(side) => self.pick_upload_paths(side, cx),
            ContextAction::FileDownload(side) => self.download_selected(side, cx),
            ContextAction::FileToggleSort(side) => self.cycle_sort(side, cx),
            ContextAction::FileSortBy(side, key, ascending) => {
                if let Some(browser) = self.browser_mut(&side) {
                    browser.sort_key = key;
                    browser.ascending = ascending;
                }
            }
            ContextAction::FileCopyPath(paths) => {
                cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n")));
                self.toast("Copied path");
            }
            ContextAction::FileCopyName(names) => {
                cx.write_to_clipboard(ClipboardItem::new_string(names.join("\n")));
                self.toast("Copied name");
            }
            ContextAction::FileOpenWith(side, item, app) => {
                if self.side_is_remote(&side) {
                    self.open_remote_with_app(&side, &item, Some(app), cx);
                } else {
                    self.open_local_with_app(&item, &app, cx);
                }
            }
            ContextAction::FileOpenWithDialog(side, item) => {
                if self.side_is_remote(&side) {
                    self.open_remote_with_app(&side, &item, None, cx);
                } else {
                    self.open_local_with_dialog(&item, cx);
                }
            }
            ContextAction::PanelDock(panel, dock) => {
                self.move_panel_to_dock(panel, dock, None, cx);
            }
            ContextAction::PanelHide(panel) => {
                self.settings.set_panel_visible(panel, false);
                self.save_settings();
                self.refresh_terminal_sizes(cx);
            }
        }
        cx.notify();
    }

    // --- mouse helpers for terminal -----------------------------------------

    /// Absolute buffer cell under a pointer position, plus whether the point
    /// is above or below the text grid (drag auto-scroll).
    pub fn session_cell_at(&self, session_id: &str, x: f32, y: f32) -> Option<(usize, u16, i32)> {
        let bounds = *self.terminal_bounds.lock().get(session_id)?;
        let session = self.sessions.get(session_id)?;
        let term = session.term.as_ref()?;
        // The gutter column is only drawn in the normal buffer.
        let gutter = if self.gutter_width() > 0.0 && !term.screen().alternate_screen() {
            self.gutter_width()
        } else {
            0.0
        };
        let cols = session.cols.max(1) as f32;
        let cell_w = self.terminal_cell_width().max(1.0);
        let line_h = self.terminal_line_height();
        let left = f32::from(bounds.left()) + gutter;
        let top = f32::from(bounds.top());
        let edge = if y < top {
            -1
        } else if y > top + f32::from(bounds.size.height) {
            1
        } else {
            0
        };
        let col = ((x - left) / cell_w).floor();
        let row = ((y - top) / line_h).floor();
        let col = col.clamp(0.0, cols - 1.0) as u16;
        let row = row.clamp(0.0, session.rows.saturating_sub(1) as f32) as usize;
        let top_abs = session
            .scrollback_len
            .saturating_sub(term.screen().scrollback());
        Some((top_abs + row, col, edge))
    }

    /// Whether the program in this session asked for mouse events, in which
    /// case clicks belong to it rather than to a selection.
    pub fn terminal_tracks_mouse(&self, session_id: &str) -> bool {
        self.sessions
            .get(session_id)
            .and_then(|session| session.term.as_ref())
            .map(|term| term.screen().mouse_protocol_mode() != vt100::MouseProtocolMode::None)
            .unwrap_or(false)
    }

    /// Converts an absolute buffer cell to the screen cell a mouse report
    /// carries.
    fn visible_mouse_cell(&self, session_id: &str, cell: (usize, u16)) -> (u16, u16) {
        let (top, rows) = self
            .sessions
            .get(session_id)
            .map(|session| (session.scrollback_len, session.rows))
            .unwrap_or((0, 1));
        let row = cell
            .0
            .saturating_sub(top)
            .min(rows.saturating_sub(1) as usize);
        (row as u16, cell.1)
    }

    /// Sends an xterm mouse report to the program in `session_id`.
    fn send_mouse_report(
        &mut self,
        session_id: &str,
        cell: (u16, u16),
        button: u8,
        press: bool,
        motion: bool,
    ) {
        let Some(term) = self
            .sessions
            .get(session_id)
            .and_then(|session| session.term.as_ref())
        else {
            return;
        };
        let encoding = term.screen().mouse_protocol_encoding();
        let (row, col) = cell;
        let mut code = button;
        if motion {
            code += 32;
        }
        let payload = match encoding {
            vt100::MouseProtocolEncoding::Sgr => format!(
                "\x1b[<{code};{};{}{}",
                col + 1,
                row + 1,
                if press { 'M' } else { 'm' }
            ),
            vt100::MouseProtocolEncoding::Utf8 => {
                let x = 33 + col as u32 + 1;
                let y = 33 + row as u32 + 1;
                let mut text = String::from("\x1b[M");
                text.push(char::from_u32(32 + code as u32).unwrap_or(' '));
                text.push(char::from_u32(x).unwrap_or('!'));
                text.push(char::from_u32(y).unwrap_or('!'));
                text
            }
            vt100::MouseProtocolEncoding::Default => {
                let mut text = String::from("\x1b[M");
                text.push(char::from_u32(32 + code as u32).unwrap_or(' '));
                text.push(char::from_u32((col as u32 + 33).min(255)).unwrap_or('!'));
                text.push(char::from_u32((row as u32 + 33).min(255)).unwrap_or('!'));
                text
            }
        };
        if let Err(error) = self.write_session_input(session_id, &payload) {
            self.toast(error);
        }
    }

    pub fn terminal_mouse_down(
        &mut self,
        session_id: &str,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        self.activate_tab(session_id, cx);
        // Clicking the terminal hands the keyboard back to it, whatever panel
        // or field had focus before.
        self.focus_kind = FocusKind::Terminal;
        // A program that enabled mouse tracking owns the clicks, unless Shift
        // is held to force a selection.
        if !event.modifiers.shift
            && self.terminal_tracks_mouse(session_id)
            && let Some((row, col, _)) = self.session_cell_at(
                session_id,
                f32::from(event.position.x),
                f32::from(event.position.y),
            )
        {
            let button = match event.button {
                MouseButton::Left => 0,
                MouseButton::Middle => 1,
                MouseButton::Right => 2,
                _ => return,
            };
            let cell = self.visible_mouse_cell(session_id, (row, col));
            self.last_mouse_cell = Some(cell);
            self.send_mouse_report(session_id, cell, button, true, false);
            self.selecting = None;
            self.mouse_button_down = true;
            self.mouse_button = button;
            cx.notify();
            return;
        }
        if event.button == MouseButton::Left {
            if let Some((row, col, _)) = self.session_cell_at(
                session_id,
                f32::from(event.position.x),
                f32::from(event.position.y),
            ) {
                if event.click_count >= 2 {
                    // Double click selects the word, triple click the line.
                    let span = self.sessions.get_mut(session_id).and_then(|session| {
                        session
                            .term
                            .as_mut()
                            .and_then(|term| term.word_span(row, col, event.click_count >= 3))
                    });
                    if let Some(span) = span {
                        if let Some(session) = self.sessions.get_mut(session_id) {
                            session.selection = Some(span);
                            session.drag_anchor = Some(span.0);
                            session.drag_moved = true;
                        }
                        self.selecting = Some(session_id.to_string());
                        cx.notify();
                        return;
                    }
                }
                if let Some(session) = self.sessions.get_mut(session_id) {
                    session.selection = Some(((row, col), (row, col)));
                    session.drag_anchor = Some((row, col));
                    session.drag_moved = false;
                }
                self.selecting = Some(session_id.to_string());
            }
        } else if event.button == MouseButton::Middle {
            self.paste_clipboard(cx);
        } else if event.button == MouseButton::Right {
            if self.settings.right_click == "copyPaste" {
                let copy_on_select = self.settings.copy_on_select;
                let has_selection = self
                    .sessions
                    .get(session_id)
                    .and_then(|s| s.selection)
                    .is_some();
                if !copy_on_select && has_selection {
                    // Windows Terminal semantics: this click consumes the
                    // selection, so the next right click pastes.
                    if self.copy_selection(cx)
                        && let Some(session) = self.sessions.get_mut(session_id)
                    {
                        session.selection = None;
                    }
                } else {
                    self.paste_clipboard(cx);
                }
            } else {
                // Menu mode mirrors xterm's `rightClickSelectsWord`: the word
                // under the pointer becomes the selection before the menu
                // opens, so Copy acts on it immediately.
                if let Some((row, col, _)) = self.session_cell_at(
                    session_id,
                    f32::from(event.position.x),
                    f32::from(event.position.y),
                ) {
                    let span = self
                        .sessions
                        .get_mut(session_id)
                        .and_then(|session| session.term.as_mut())
                        .and_then(|term| term.word_span(row, col, false));
                    if let Some(span) = span
                        && let Some(session) = self.sessions.get_mut(session_id)
                    {
                        session.selection = Some(span);
                        session.drag_anchor = Some(span.0);
                        session.drag_moved = false;
                    }
                }
                self.open_terminal_context_menu(
                    session_id.to_string(),
                    f32::from(event.position.x),
                    f32::from(event.position.y),
                    cx,
                );
            }
        }
        cx.notify();
    }

    pub fn terminal_mouse_move(
        &mut self,
        session_id: &str,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        if let Some((row, col, _)) = self.session_cell_at(session_id, x, y) {
            self.last_mouse_cell = Some(self.visible_mouse_cell(session_id, (row, col)));
            // Programs using any-motion tracking hear about plain movement.
            if !self
                .selecting
                .as_deref()
                .map(|id| id == session_id)
                .unwrap_or(false)
                && self.mouse_button_down
                && self.terminal_tracks_mouse(session_id)
            {
                let cell = self.last_mouse_cell.unwrap_or((0, 0));
                self.send_mouse_report(session_id, cell, 0, true, true);
            }
        }
        if self.selecting.as_deref() != Some(session_id) {
            return;
        }
        let Some((mut row, col, edge)) = self.session_cell_at(session_id, x, y) else {
            return;
        };
        // Dragging past the top or bottom edge scrolls the buffer so a
        // selection can reach beyond one screen.
        if edge != 0
            && let Some(session) = self.sessions.get_mut(session_id)
        {
            let rows = session.rows;
            if let Some(term) = session.term.as_mut() {
                term.scroll(-edge);
                session.scrollback_len = term.total_scrollback();
                row = session
                    .scrollback_len
                    .saturating_sub(term.screen().scrollback())
                    + if edge > 0 {
                        rows.saturating_sub(1) as usize
                    } else {
                        0
                    };
            }
        }
        if let Some(session) = self.sessions.get_mut(session_id) {
            let Some(anchor) = session.drag_anchor else {
                return;
            };
            session.selection = Some((anchor, (row, col)));
            session.drag_moved = true;
        }
        cx.notify();
    }

    pub fn terminal_mouse_up(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if self.mouse_button_down && self.terminal_tracks_mouse(session_id) {
            self.mouse_button_down = false;
            let button = self.mouse_button;
            if let Some(cell) = self.last_mouse_cell {
                self.send_mouse_report(session_id, cell, button, false, false);
            }
            cx.notify();
            return;
        }
        if self.selecting.as_deref() != Some(session_id) {
            return;
        }
        self.selecting = None;
        let moved = self
            .sessions
            .get(session_id)
            .map(|session| session.drag_moved)
            .unwrap_or(false);
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.drag_anchor = None;
            // A plain click only places the cursor; it must not overwrite the
            // clipboard under copy-on-select.
            if !moved {
                session.selection = None;
            }
        }
        if moved && self.settings.copy_on_select {
            self.activate_tab(session_id, cx);
            self.copy_selection(cx);
        }
        cx.notify();
    }

    pub fn terminal_scrolled(
        &mut self,
        session_id: &str,
        delta_lines: i32,
        cell: Option<(usize, u16)>,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        if !shift
            && delta_lines != 0
            && self.terminal_tracks_mouse(session_id)
            && let Some(cell) = cell
        {
            let cell = self.visible_mouse_cell(session_id, cell);
            // Wheel events go to the program as buttons 64/65.
            let button = if delta_lines > 0 { 64 } else { 65 };
            for _ in 0..delta_lines.unsigned_abs().min(3) {
                self.send_mouse_report(session_id, cell, button, true, false);
            }
            cx.notify();
            return;
        }
        if let Some(session) = self.sessions.get_mut(session_id)
            && let Some(term) = session.term.as_mut()
        {
            term.scroll(delta_lines);
        }
        cx.notify();
    }

    pub fn begin_terminal_scrollbar(&mut self, session_id: &str, y: f32, cx: &mut Context<Self>) {
        self.terminal_scrollbar_drag = Some(session_id.to_string());
        self.drag_terminal_scrollbar(y, cx);
        cx.notify();
    }

    pub fn drag_terminal_scrollbar(&mut self, y: f32, cx: &mut Context<Self>) {
        let Some(session_id) = self.terminal_scrollbar_drag.clone() else {
            return;
        };
        let Some(bounds) = self
            .terminal_scrollbar_bounds
            .lock()
            .get(&session_id)
            .copied()
        else {
            return;
        };
        let top = f32::from(bounds.origin.y);
        let height = f32::from(bounds.size.height);
        if height <= 0.0 {
            return;
        }
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return;
        };
        let scrollback = session.scrollback_len;
        if scrollback == 0 {
            return;
        }
        let rows = session.rows.max(1) as f32;
        let thumb_frac = (rows / (scrollback as f32 + rows)).clamp(0.04, 1.0);
        let thumb_h = height * thumb_frac;
        let max_top = (height - thumb_h).max(1.0);
        let thumb_top = ((y - top) - thumb_h / 2.0).clamp(0.0, max_top);
        let fraction_from_top = thumb_top / max_top;
        let offset = ((1.0 - fraction_from_top) * scrollback as f32).round() as usize;
        if let Some(term) = session.term.as_mut() {
            term.set_scrollback_offset(offset);
        }
        cx.notify();
    }

    pub fn end_terminal_scrollbar(&mut self) {
        self.terminal_scrollbar_drag = None;
    }

    pub fn tmux_pane_scrolled(&mut self, pane_id: &str, delta_lines: i32, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id() else {
            return;
        };
        if let Some(pane) = self
            .sessions
            .get_mut(&session_id)
            .and_then(|session| session.tmux.as_mut())
            .and_then(|tmux| tmux.panes.get_mut(pane_id))
        {
            pane.view.scroll(delta_lines);
        }
        cx.notify();
    }

    /// Whether the active terminal (or the active tmux pane) has a selection.
    pub fn active_has_selection(&self) -> bool {
        let Some(session) = self.active_session() else {
            return false;
        };
        if let Some(tmux) = session.tmux.as_ref().filter(|tmux| tmux.visible)
            && let Some(pane) = tmux.active_pane.as_ref().and_then(|id| tmux.panes.get(id))
        {
            return pane.selection.is_some();
        }
        session.selection.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidePanel {
    Sessions,
    Filer,
    Sender,
    Monitor,
}

impl SidePanel {
    pub fn panel_name(self) -> PanelName {
        match self {
            SidePanel::Sessions => PanelName::Sessions,
            SidePanel::Filer => PanelName::Filer,
            SidePanel::Sender => PanelName::Sender,
            SidePanel::Monitor => PanelName::Monitor,
        }
    }
}

#[derive(Clone, Copy)]
pub enum ExportKind {
    Sessions,
    ImportSessions,
    Settings,
    ImportSettings,
}

pub fn core_theme(mode: ThemeMode) -> CoreTheme {
    match mode {
        ThemeMode::Dark => CoreTheme::Dark,
        ThemeMode::Light => CoreTheme::Light,
        ThemeMode::SerialxDark => CoreTheme::SerialxDark,
        ThemeMode::SerialxLight => CoreTheme::SerialxLight,
    }
}

pub fn default_profile(kind: SessionKind, group_id: Option<String>) -> SessionProfile {
    let mut profile = SessionProfile {
        id: String::new(),
        name: String::new(),
        kind,
        color: None,
        group_id,
        encoding: None,
        locale: None,
        backspace: None,
        record: false,
        record_dir: None,
        confirm_close: None,
        shell: None,
        cwd: None,
        host: None,
        port: None,
        username: None,
        auth: None,
        password: None,
        private_key_path: None,
        passphrase: None,
        jump_profile_id: None,
        legacy_compat: false,
        auto_sftp: None,
        legacy_algorithms: false,
        lenient_key_encoding: false,
        port_name: None,
        baud_rate: None,
        data_bits: None,
        stop_bits: None,
        parity: None,
        flow_control: None,
    };
    // The name stays empty so the dialog can show where it would fall back to
    // (host, port or "shell") and the saved name follows the target.
    match kind {
        SessionKind::Local => {}
        SessionKind::Ssh => {
            profile.port = Some(22);
            profile.auth = Some(AuthKind::Password);
        }
        SessionKind::Sftp => {
            profile.port = Some(22);
            profile.auth = Some(AuthKind::Password);
        }
        SessionKind::Ftp => {
            profile.port = Some(21);
        }
        SessionKind::Telnet => {
            profile.port = Some(23);
        }
        SessionKind::Serial => {
            profile.name = "Serial".into();
            profile.baud_rate = Some(115200);
            profile.data_bits = Some(8);
            profile.stop_bits = Some(1);
            profile.parity = Some("none".into());
            profile.flow_control = Some("none".into());
        }
    }
    profile
}

pub fn kind_label(kind: SessionKind) -> &'static str {
    match kind {
        SessionKind::Local => "Local Shell",
        SessionKind::Ssh => "SSH",
        SessionKind::Sftp => "SFTP",
        SessionKind::Ftp => "FTP",
        SessionKind::Telnet => "Telnet",
        SessionKind::Serial => "Serial",
    }
}

pub fn kind_key(kind: SessionKind) -> &'static str {
    match kind {
        SessionKind::Local => "local",
        SessionKind::Ssh => "ssh",
        SessionKind::Sftp => "sftp",
        SessionKind::Ftp => "ftp",
        SessionKind::Telnet => "telnet",
        SessionKind::Serial => "serial",
    }
}

pub fn join_path(base: &str, name: &str) -> String {
    Path::new(base).join(name).to_string_lossy().into_owned()
}

pub fn join_remote(base: &str, name: &str) -> String {
    if base.ends_with('/') {
        format!("{base}{name}")
    } else {
        format!("{base}/{name}")
    }
}

pub fn remote_parent(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".into();
    }
    match trimmed.rsplit_once('/') {
        Some(("", _)) => "/".into(),
        Some((parent, _)) => parent.to_string(),
        None => "/".into(),
    }
}

pub fn local_parent(path: &str) -> String {
    Path::new(path)
        .parent()
        .map(|p| {
            let s = p.to_string_lossy().into_owned();
            if s.is_empty() { "/".into() } else { s }
        })
        .unwrap_or_else(|| "/".into())
}

pub(crate) fn chord_from_key(key: &str, mods: gpui::Modifiers) -> Option<KeyChord> {
    // Validation (real modifier, reserved chords, tab digits) lives in
    // `shortcuts::chord_problem`, so the recorder can show a reasoned error
    // instead of silently ignoring the key.
    let code = code_from_key(key)?;
    Some(KeyChord {
        ctrl: mods.control,
        alt: mods.alt,
        shift: mods.shift,
        meta: mods.platform,
        code,
    })
}

fn has_unsafe_controls(text: &str) -> bool {
    text.chars().any(|c| {
        let code = c as u32;
        (code < 0x20 && !matches!(c, '\n' | '\r' | '\t')) || (0x7f..0xa0).contains(&code)
    })
}

fn multiline(text: &str) -> bool {
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    trimmed.contains('\n')
}

fn update_transfer_progress(
    app: &mut EdgeTermApp,
    transfer: Option<&str>,
    transferred: u64,
    total: u64,
) {
    let key = transfer.unwrap_or("_");
    if let Some(entry) = app.transfers.get_mut(key) {
        entry.transferred = transferred;
        entry.total = total;
    }
}

pub fn terminal_key_bytes(
    key: &str,
    mods: gpui::Modifiers,
    app_cursor: bool,
    backspace_control_h: bool,
    key_char: Option<&str>,
) -> Option<String> {
    let ctrl = mods.control;
    let alt = mods.alt;
    let shift = mods.shift;
    let platform = mods.platform;

    // Alt+arrow readline / modifier sequences.
    if alt && !ctrl && !platform && !shift {
        let seq = match key {
            "left" => Some(if cfg!(target_os = "macos") {
                "\x1bb"
            } else {
                "\x1b[1;5D"
            }),
            "right" => Some(if cfg!(target_os = "macos") {
                "\x1bf"
            } else {
                "\x1b[1;5C"
            }),
            "up" => Some("\x1b[1;5A"),
            "down" => Some("\x1b[1;5B"),
            _ => None,
        };
        if let Some(seq) = seq {
            return Some(seq.to_string());
        }
    }

    let base = match key {
        "enter" | "return" => "\r".to_string(),
        "tab" if shift => "\x1b[Z".to_string(),
        "tab" => "\t".to_string(),
        "backspace" => {
            let single_ctrl = ctrl && !alt && !platform && !shift;
            let code = if single_ctrl {
                if backspace_control_h { "\x7f" } else { "\x08" }
            } else if backspace_control_h {
                "\x08"
            } else {
                "\x7f"
            };
            code.to_string()
        }
        "escape" => "\x1b".to_string(),
        "up" => {
            if app_cursor {
                "\x1bOA".to_string()
            } else {
                "\x1b[A".to_string()
            }
        }
        "down" => {
            if app_cursor {
                "\x1bOB".to_string()
            } else {
                "\x1b[B".to_string()
            }
        }
        "right" => {
            if app_cursor {
                "\x1bOC".to_string()
            } else {
                "\x1b[C".to_string()
            }
        }
        "left" => {
            if app_cursor {
                "\x1bOD".to_string()
            } else {
                "\x1b[D".to_string()
            }
        }
        "home" => "\x1b[H".to_string(),
        "end" => "\x1b[F".to_string(),
        "insert" => "\x1b[2~".to_string(),
        "delete" => "\x1b[3~".to_string(),
        "pageup" => "\x1b[5~".to_string(),
        "pagedown" => "\x1b[6~".to_string(),
        "f1" => "\x1bOP".to_string(),
        "f2" => "\x1bOQ".to_string(),
        "f3" => "\x1bOR".to_string(),
        "f4" => "\x1bOS".to_string(),
        "f5" => "\x1b[15~".to_string(),
        "f6" => "\x1b[17~".to_string(),
        "f7" => "\x1b[18~".to_string(),
        "f8" => "\x1b[19~".to_string(),
        "f9" => "\x1b[20~".to_string(),
        "f10" => "\x1b[21~".to_string(),
        "f11" => "\x1b[23~".to_string(),
        "f12" => "\x1b[24~".to_string(),
        _ => {
            if platform && !ctrl && !alt {
                // On macOS Cmd+key combos are not terminal input.
                return None;
            }
            if ctrl && !alt && !platform {
                if key.len() == 1 {
                    let b = key.as_bytes()[0];
                    if b.is_ascii_alphabetic() {
                        return Some(
                            (((b.to_ascii_uppercase() - b'A' + 1) & 0x1f) as char).to_string(),
                        );
                    }
                    if key == "space" {
                        return Some("\0".to_string());
                    }
                    if key == "[" || key == "\\" || key == "]" {
                        return Some(((b & 0x1f) as char).to_string());
                    }
                }
                return None;
            }
            if let Some(ch) = key_char {
                ch.to_string()
            } else if key.chars().count() == 1 {
                key.to_string()
            } else if key == "space" {
                " ".to_string()
            } else {
                return None;
            }
        }
    };
    if alt && !platform {
        Some(format!("\x1b{base}"))
    } else {
        Some(base)
    }
}

pub fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// On Windows an OSC 7 path such as `/C:/Users/x` names a drive path.
pub fn local_path_from_url_path(path: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        if let Some(rest) = path.strip_prefix('/') {
            let bytes = rest.as_bytes();
            if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                return rest.replace('/', "\\");
            }
        }
    }
    path.to_string()
}

pub fn default_file_path(filename: &str) -> String {
    home_dir().join(filename).to_string_lossy().into_owned()
}

/// Defaults for terminal encodings offered in the session dialog.
pub const ENCODINGS: &[&str] = &[
    "utf-8",
    "gb18030",
    "gbk",
    "big5",
    "shift_jis",
    "euc-jp",
    "euc-kr",
    "windows-1252",
    "windows-1251",
    "koi8-r",
];

/// Default session colour swatches (the session dialog palette). Mirrors
/// `SESSION_COLORS` in `src/types.ts`.
pub const SESSION_COLORS: &[&str] = &[
    "#4ea1f3", "#3fb950", "#e3b341", "#f85149", "#bc8cff", "#39c5cf", "#ff7b72", "#a5d6ff",
    "#f0883e", "#db61a2", "#7ee787", "#6e8cff", "#2db89a", "#f0c36e", "#e56bce", "#d2a8ff",
];

/// Common serial baud rates offered beside the baud-rate field.
pub const COMMON_BAUD_RATES: &[&str] = &[
    "1200", "2400", "4800", "9600", "14400", "19200", "38400", "57600", "115200", "230400",
    "460800", "500000", "576000", "921600", "1000000", "1500000", "2000000", "3000000", "4000000",
];

/// The stable session colour seed used when a profile carries no explicit one.
pub fn color_for_session(seed: &str) -> &'static str {
    let mut hash: u32 = 0;
    for ch in seed.chars() {
        hash = hash.wrapping_mul(31).wrapping_add(ch as u32);
    }
    SESSION_COLORS[(hash as usize) % SESSION_COLORS.len()]
}

/// A random session colour, picked when a new session dialog opens.
pub fn random_session_color() -> &'static str {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mixed = time ^ n.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    SESSION_COLORS[(mixed as usize) % SESSION_COLORS.len()]
}

/// A group belongs to one canonical category: FTP and SFTP share "ftp", SSH
/// and Telnet share "ssh".
pub fn group_category(kind: SessionKind) -> SessionKind {
    match kind {
        SessionKind::Sftp => SessionKind::Ftp,
        SessionKind::Telnet => SessionKind::Ssh,
        other => other,
    }
}

/// A profile's default port, as text, for the session dialog.
pub fn default_port(kind: SessionKind) -> &'static str {
    match kind {
        SessionKind::Ssh | SessionKind::Sftp => "22",
        SessionKind::Ftp => "21",
        SessionKind::Telnet => "23",
        _ => "",
    }
}

/// The port a session dialog should hold after switching from `old_kind` to
/// `new_kind`. Within a shared category (SSH/Telnet, SFTP/FTP) a custom port
/// survives and only a still-default port follows the protocol's default;
/// across categories the new protocol starts at its own default.
pub fn port_after_kind_switch(
    old_kind: SessionKind,
    new_kind: SessionKind,
    current_port: &str,
) -> String {
    let same_category = group_category(old_kind) == group_category(new_kind);
    let old_default = default_port(old_kind);
    let keep_custom = same_category
        && !old_default.is_empty()
        && !current_port.is_empty()
        && current_port != old_default;
    if keep_custom {
        current_port.to_string()
    } else {
        default_port(new_kind).to_string()
    }
}

/// Top-level headings of the Session panel, in display order. FTP and SFTP
/// share one heading as do SSH and Telnet, mirroring `SESSION_SECTIONS` in
/// `src/sessionGroups.ts`.
pub const SESSION_SECTIONS: &[(SessionKind, &[SessionKind], &str)] = &[
    (
        SessionKind::Ssh,
        &[SessionKind::Ssh, SessionKind::Telnet],
        "SSH / Telnet Sessions",
    ),
    (
        SessionKind::Ftp,
        &[SessionKind::Ftp, SessionKind::Sftp],
        "(S)FTP Sessions",
    ),
    (
        SessionKind::Serial,
        &[SessionKind::Serial],
        "Serial Sessions",
    ),
    (SessionKind::Local, &[SessionKind::Local], "Shell Sessions"),
];

/// The Session panel heading a session kind is listed under.
pub fn section_label(kind: SessionKind) -> &'static str {
    SESSION_SECTIONS
        .iter()
        .find(|(_, kinds, _)| kinds.contains(&kind))
        .map(|(_, _, label)| *label)
        .unwrap_or_else(|| kind_label(kind))
}

/// The parent a group is drawn under. A parent that no longer exists (or
/// belongs to another category) is treated as `None` so the group still shows
/// at its section root instead of disappearing.
pub fn effective_parent_id(groups: &[SessionGroup], group: &SessionGroup) -> Option<String> {
    let parent_id = group.parent_id.as_deref()?;
    if parent_id.is_empty() || parent_id == group.id {
        return None;
    }
    groups
        .iter()
        .find(|g| g.id == parent_id && group_category(g.kind) == group_category(group.kind))
        .map(|g| g.id.clone())
}

/// The group a profile is drawn in, or `None` for its section root.
pub fn effective_group_id(groups: &[SessionGroup], profile: &SessionProfile) -> Option<String> {
    let group_id = profile.group_id.as_deref()?;
    groups
        .iter()
        .find(|g| g.id == group_id && group_category(g.kind) == group_category(profile.kind))
        .map(|g| g.id.clone())
}

/// Direct subgroups of `parent` under a section, sorted case-insensitively by
/// name (folders first, then profiles at each level).
pub fn child_groups<'a>(
    groups: &'a [SessionGroup],
    kind: SessionKind,
    parent: Option<&str>,
) -> Vec<&'a SessionGroup> {
    let category = group_category(kind);
    let mut out: Vec<&SessionGroup> = groups
        .iter()
        .filter(|g| {
            group_category(g.kind) == category
                && effective_parent_id(groups, g).as_deref() == parent
        })
        .collect();
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

/// Every group of a section, depth-first in the order the Session panel draws
/// them, paired with its nesting depth. Defensive against cycles in
/// hand-edited files.
pub fn flatten_groups(groups: &[SessionGroup], kind: SessionKind) -> Vec<(SessionGroup, usize)> {
    fn visit(
        groups: &[SessionGroup],
        kind: SessionKind,
        parent: Option<&str>,
        depth: usize,
        seen: &mut HashSet<String>,
        out: &mut Vec<(SessionGroup, usize)>,
    ) {
        for group in child_groups(groups, kind, parent) {
            if !seen.insert(group.id.clone()) {
                continue;
            }
            out.push((group.clone(), depth));
            visit(groups, kind, Some(&group.id), depth + 1, seen, out);
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    visit(groups, kind, None, 0, &mut seen, &mut out);
    out
}

/// Group names from the section root down to `id` (e.g. `["prod", "eu"]`),
/// following effective parents and stopping on cycles.
pub fn group_path(groups: &[SessionGroup], id: Option<&str>) -> Vec<String> {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor = id.map(str::to_string);
    while let Some(cursor_id) = cursor {
        if !seen.insert(cursor_id.clone()) {
            break;
        }
        let Some(group) = groups.iter().find(|g| g.id == cursor_id) else {
            break;
        };
        names.insert(0, group.name.clone());
        cursor = effective_parent_id(groups, group);
    }
    names
}

/// "SSH / Telnet Sessions / prod / eu" — where a group or profile lives.
pub fn describe_location(
    groups: &[SessionGroup],
    kind: SessionKind,
    group_id: Option<&str>,
) -> String {
    let mut parts = vec![section_label(kind).to_string()];
    parts.extend(group_path(groups, group_id));
    parts.join(" / ")
}

/// One row of the Session panel tree.
#[derive(Clone)]

pub enum SessionPanelRow {
    Group {
        group: SessionGroup,
        depth: usize,
        /// Profiles in the group and all of its subgroups.
        count: usize,
        collapsed: bool,
    },
    Profile {
        profile: Box<SessionProfile>,
        depth: usize,
    },
}

/// One top-level heading of the Session panel together with its visible rows.
#[derive(Clone)]
pub struct SessionPanelSection {
    pub kind: SessionKind,
    pub label: &'static str,
    pub count: usize,
    pub collapsed: bool,
    pub rows: Vec<SessionPanelRow>,
}

/// Whether a Session tree node is open. Section headings start open; groups
/// start closed until the user opens them.
pub fn tree_node_is_open(tree_open: &HashMap<String, bool>, key: &str) -> bool {
    tree_open
        .get(key)
        .copied()
        .unwrap_or_else(|| key.starts_with("kind:"))
}

fn sort_profiles_by_name(profiles: &mut [SessionProfile]) {
    profiles.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// Builds the Session panel's sections and rows, matching the React panel:
/// built-in Local Shell first, merged SSH/Telnet and (S)FTP sections, folders
/// before profiles at every level (both sorted case-insensitively), groups
/// collapsed by default, and filtering that ignores collapse state and hides
/// empty groups.
pub fn session_panel_sections(
    profiles: &[SessionProfile],
    groups: &[SessionGroup],
    filter: &str,
    tree_open: &HashMap<String, bool>,
) -> Vec<SessionPanelSection> {
    let needle = filter.trim().to_lowercase();
    let filtering = !needle.is_empty();
    let mut visible: Vec<SessionProfile> = Vec::new();
    let local = local_shell_profile();
    if !filtering || local.name.to_lowercase().contains(&needle) {
        visible.push(local);
    }
    for profile in profiles {
        if !filtering || profile.name.to_lowercase().contains(&needle) {
            visible.push(profile.clone());
        }
    }

    fn walk(
        groups: &[SessionGroup],
        section_kind: SessionKind,
        by_group: &HashMap<Option<String>, Vec<SessionProfile>>,
        filtering: bool,
        tree_open: &HashMap<String, bool>,
        parent: Option<&str>,
        depth: usize,
    ) -> (Vec<SessionPanelRow>, usize) {
        let mut rows = Vec::new();
        let mut count = 0;
        for group in child_groups(groups, section_kind, parent) {
            let group = group.clone();
            let (sub_rows, sub_count) = walk(
                groups,
                section_kind,
                by_group,
                filtering,
                tree_open,
                Some(&group.id),
                depth + 1,
            );
            if filtering && sub_count == 0 {
                continue;
            }
            let collapsed = if filtering {
                false
            } else {
                !tree_node_is_open(tree_open, &format!("group:{}", group.id))
            };
            rows.push(SessionPanelRow::Group {
                group,
                depth,
                count: sub_count,
                collapsed,
            });
            if !collapsed {
                rows.extend(sub_rows);
            }
            count += sub_count;
        }
        let key = parent.map(str::to_string);
        if let Some(members) = by_group.get(&key) {
            for profile in members {
                rows.push(SessionPanelRow::Profile {
                    profile: Box::new(profile.clone()),
                    depth,
                });
                count += 1;
            }
        }
        (rows, count)
    }

    let mut sections = Vec::new();
    for (section_kind, kinds, label) in SESSION_SECTIONS {
        let section_kind = *section_kind;
        let mut by_group: HashMap<Option<String>, Vec<SessionProfile>> = HashMap::new();
        for profile in &visible {
            if !kinds.contains(&profile.kind) {
                continue;
            }
            let group_id = effective_group_id(groups, profile);
            by_group.entry(group_id).or_default().push(profile.clone());
        }
        for members in by_group.values_mut() {
            sort_profiles_by_name(members);
        }
        let (rows, count) = walk(
            groups,
            section_kind,
            &by_group,
            filtering,
            tree_open,
            None,
            1,
        );
        let collapsed = !filtering
            && !tree_node_is_open(tree_open, &format!("kind:{}", kind_key(section_kind)));
        sections.push(SessionPanelSection {
            kind: section_kind,
            label,
            count,
            collapsed,
            rows,
        });
    }
    sections
}

/// Flatten a kind category's groups depth-first, returning `(id, path)` pairs
/// in the same order as the Session panel's tree.
pub fn flattened_group_choices(
    groups: &[SessionGroup],
    kind: SessionKind,
) -> Vec<(String, String)> {
    flatten_groups(groups, kind)
        .into_iter()
        .map(|(group, _)| {
            let path = group_path(groups, Some(&group.id)).join(" / ");
            (group.id, path)
        })
        .collect()
}

/// The built-in, unsaved Local Shell entry shown at the top of the Shell
/// section, matching `LOCAL_SHELL_PROFILE` in `SessionPanel.tsx`.
pub fn local_shell_profile() -> SessionProfile {
    let mut profile = default_profile(SessionKind::Local, None);
    profile.name = "Local Shell".into();
    profile.color = Some("#3fb950".into());
    profile
}

/// One-line connection target used for row tooltips and the delete prompt.
pub fn profile_target(lang: &str, profile: &SessionProfile, jump_host: Option<&str>) -> String {
    let via = jump_host
        .map(|name| crate::i18n::translate(lang, " via {name}", &[("name", name)]))
        .unwrap_or_default();
    match profile.kind {
        SessionKind::Ssh | SessionKind::Sftp => format!(
            "{}@{}:{}{}",
            profile.username.clone().unwrap_or_default(),
            profile.host.clone().unwrap_or_default(),
            profile.port.unwrap_or(22),
            via
        ),
        SessionKind::Telnet => format!(
            "telnet {}:{}",
            profile.host.clone().unwrap_or_default(),
            profile.port.unwrap_or(23)
        ),
        SessionKind::Ftp => format!(
            "{}@{}:{}",
            profile
                .username
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "anonymous".into()),
            profile.host.clone().unwrap_or_default(),
            profile.port.unwrap_or(21)
        ),
        SessionKind::Serial => format!(
            "{} @ {}",
            profile.port_name.clone().unwrap_or_default(),
            profile.baud_rate.unwrap_or(115200)
        ),
        SessionKind::Local => profile
            .shell
            .clone()
            .unwrap_or_else(|| t(lang, "default shell").to_string()),
    }
}

/// Number of saved Sender commands scoped to a single profile.
pub fn scoped_commands_for_profile(commands: &[SavedCommand], profile_id: &str) -> usize {
    commands
        .iter()
        .filter(
            |command| matches!(&command.scope, CommandScope::Profile { id } if id == profile_id),
        )
        .count()
}

/// Counts of sessions and scoped Sender commands removed with a group,
/// matching the recursive `confirmDeleteGroup` stats in `SessionPanel.tsx`.
pub fn delete_group_counts(
    groups: &[SessionGroup],
    profiles: &[SessionProfile],
    commands: &[SavedCommand],
    group_id: &str,
) -> (usize, usize) {
    // Matches React's `inSubtree`: climb effective parents from the given id,
    // stopping on a cycle, so dangling/cross-category parents are handled the
    // same way the tree renders them.
    let in_subtree = |start: Option<&str>| -> bool {
        let mut cursor = start.map(str::to_string);
        let mut seen = HashSet::new();
        while let Some(id) = cursor {
            if id == group_id {
                return true;
            }
            if !seen.insert(id.clone()) {
                break;
            }
            cursor = groups
                .iter()
                .find(|g| g.id == id)
                .and_then(|g| effective_parent_id(groups, g));
        }
        false
    };
    let inside_ids: HashSet<String> = profiles
        .iter()
        .filter(|profile| {
            // `effective_group_id` returns None for a dangling parent, which
            // is never part of a subgroup tree.
            in_subtree(effective_group_id(groups, profile).as_deref())
        })
        .map(|profile| profile.id.clone())
        .collect();
    let scoped_commands = commands
        .iter()
        .filter(|command| match &command.scope {
            CommandScope::Group { id } => in_subtree(Some(id)),
            CommandScope::Profile { id } => inside_ids.contains(id),
            CommandScope::Global | CommandScope::Kind { .. } => false,
        })
        .count();
    (inside_ids.len(), scoped_commands)
}

/// The consequence sentence of the Delete Group confirmation.
pub fn group_delete_consequence(lang: &str, sessions: usize, scoped_commands: usize) -> String {
    let mut contents = Vec::new();
    if sessions > 0 {
        contents.push(if sessions == 1 {
            t(lang, "1 session").to_string()
        } else {
            crate::i18n::translate(
                lang,
                "{count} sessions",
                &[("count", &sessions.to_string())],
            )
        });
    }
    if scoped_commands > 0 {
        contents.push(if scoped_commands == 1 {
            t(lang, "1 saved Sender command").to_string()
        } else {
            crate::i18n::translate(
                lang,
                "{count} saved Sender commands",
                &[("count", &scoped_commands.to_string())],
            )
        });
    }
    if contents.is_empty() {
        t(lang, "It contains no sessions.").to_string()
    } else {
        let joined = contents.join(t(lang, " and "));
        crate::i18n::translate(
            lang,
            "Its subgroups, {contents} will be deleted with it. This cannot be undone.",
            &[("contents", joined.as_str())],
        )
    }
}

pub const SENDER_COLOR_NAMES: &[&str] = &[
    "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink",
];

pub fn sender_color_hex(theme: &Theme, name: &str) -> u32 {
    match name {
        "red" => theme.tag_colors[0],
        "orange" => theme.tag_colors[1],
        "yellow" => theme.tag_colors[2],
        "green" => theme.tag_colors[3],
        // "cyan" is what older builds wrote for this slot.
        "teal" | "cyan" => theme.tag_colors[4],
        "blue" => theme.tag_colors[5],
        "purple" => theme.tag_colors[6],
        "pink" => theme.tag_colors[7],
        _ => theme.bg_field,
    }
}

pub fn color_hex_to_u32(value: &str) -> Option<u32> {
    let hex = value.trim().trim_start_matches('#');
    u32::from_str_radix(hex, 16).ok()
}

pub fn line_ending_label(ending: LineEnding) -> &'static str {
    match ending {
        LineEnding::None => "None",
        LineEnding::Lf => "LF (\\n)",
        LineEnding::Crlf => "CRLF (\\r\\n)",
    }
}

pub fn line_ending_suffix(ending: LineEnding) -> &'static str {
    match ending {
        LineEnding::None => "",
        LineEnding::Lf => "\n",
        LineEnding::Crlf => "\r\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_colors_match_react_palette_and_hash() {
        assert_eq!(SESSION_COLORS.len(), 16);
        assert_eq!(SESSION_COLORS[0], "#4ea1f3");
        assert_eq!(SESSION_COLORS[15], "#d2a8ff");
        // colorForSession uses hash = hash * 31 + codePoint (wrapping u32).
        let seed = "prod-web-01";
        let mut hash: u32 = 0;
        for ch in seed.chars() {
            hash = hash.wrapping_mul(31).wrapping_add(ch as u32);
        }
        let expected = SESSION_COLORS[(hash as usize) % SESSION_COLORS.len()];
        assert_eq!(color_for_session(seed), expected);
        assert_eq!(color_for_session(seed), color_for_session(seed));
        assert!(SESSION_COLORS.contains(&random_session_color()));
    }

    #[test]
    fn group_categories_and_default_ports_match_react() {
        assert_eq!(group_category(SessionKind::Sftp), SessionKind::Ftp);
        assert_eq!(group_category(SessionKind::Ftp), SessionKind::Ftp);
        assert_eq!(group_category(SessionKind::Telnet), SessionKind::Ssh);
        assert_eq!(group_category(SessionKind::Ssh), SessionKind::Ssh);
        assert_eq!(group_category(SessionKind::Local), SessionKind::Local);
        assert_eq!(group_category(SessionKind::Serial), SessionKind::Serial);

        assert_eq!(default_port(SessionKind::Ssh), "22");
        assert_eq!(default_port(SessionKind::Sftp), "22");
        assert_eq!(default_port(SessionKind::Ftp), "21");
        assert_eq!(default_port(SessionKind::Telnet), "23");
        assert_eq!(default_port(SessionKind::Local), "");
        assert_eq!(default_port(SessionKind::Serial), "");
    }

    #[test]
    fn port_follows_protocol_switch_like_react() {
        // Shared category: a default port tracks the protocol default.
        assert_eq!(
            port_after_kind_switch(SessionKind::Ssh, SessionKind::Telnet, "22"),
            "23"
        );
        assert_eq!(
            port_after_kind_switch(SessionKind::Sftp, SessionKind::Ftp, "22"),
            "21"
        );
        // Shared category: a custom port survives.
        assert_eq!(
            port_after_kind_switch(SessionKind::Ssh, SessionKind::Telnet, "2222"),
            "2222"
        );
        // Across categories the new protocol starts at its default.
        assert_eq!(
            port_after_kind_switch(SessionKind::Ssh, SessionKind::Ftp, "2222"),
            "21"
        );
        assert_eq!(
            port_after_kind_switch(SessionKind::Local, SessionKind::Ssh, ""),
            "22"
        );
        assert_eq!(
            port_after_kind_switch(SessionKind::Serial, SessionKind::Sftp, ""),
            "22"
        );
    }

    #[test]
    fn flattened_groups_keep_category_tree_and_paths() {
        let groups = vec![
            SessionGroup {
                id: "g-b".into(),
                name: "zeta".into(),
                kind: SessionKind::Ssh,
                parent_id: None,
            },
            SessionGroup {
                id: "g-a".into(),
                name: "alpha".into(),
                kind: SessionKind::Ssh,
                parent_id: None,
            },
            SessionGroup {
                id: "g-child".into(),
                name: "prod".into(),
                kind: SessionKind::Telnet,
                parent_id: Some("g-a".into()),
            },
            SessionGroup {
                id: "g-ftp".into(),
                name: "files".into(),
                kind: SessionKind::Ftp,
                parent_id: None,
            },
            SessionGroup {
                id: "g-sftp".into(),
                name: "nested".into(),
                kind: SessionKind::Sftp,
                parent_id: Some("g-ftp".into()),
            },
        ];
        assert_eq!(
            flattened_group_choices(&groups, SessionKind::Ssh),
            vec![
                ("g-a".to_string(), "alpha".to_string()),
                ("g-child".to_string(), "alpha / prod".to_string()),
                ("g-b".to_string(), "zeta".to_string()),
            ]
        );
        // SFTP and FTP share the canonical "ftp" category and its tree.
        assert_eq!(
            flattened_group_choices(&groups, SessionKind::Sftp),
            vec![
                ("g-ftp".to_string(), "files".to_string()),
                ("g-sftp".to_string(), "files / nested".to_string()),
            ]
        );
        assert!(flattened_group_choices(&groups, SessionKind::Serial).is_empty());
    }

    fn test_profile(
        id: &str,
        name: &str,
        kind: SessionKind,
        group_id: Option<&str>,
    ) -> SessionProfile {
        let mut profile = default_profile(kind, group_id.map(str::to_string));
        profile.id = id.into();
        profile.name = name.into();
        profile
    }

    fn test_group(id: &str, name: &str, kind: SessionKind, parent: Option<&str>) -> SessionGroup {
        SessionGroup {
            id: id.into(),
            name: name.into(),
            kind,
            parent_id: parent.map(str::to_string),
        }
    }

    fn test_command(scope: CommandScope) -> SavedCommand {
        SavedCommand {
            id: "cmd".into(),
            name: "cmd".into(),
            text: "echo hi".into(),
            ending: LineEnding::Lf,
            scope,
            color: None,
        }
    }

    #[test]
    fn session_sections_and_locations_follow_react_tree() {
        assert_eq!(
            SESSION_SECTIONS
                .iter()
                .map(|(_, _, label)| *label)
                .collect::<Vec<_>>(),
            vec![
                "SSH / Telnet Sessions",
                "(S)FTP Sessions",
                "Serial Sessions",
                "Shell Sessions",
            ]
        );
        assert_eq!(section_label(SessionKind::Telnet), "SSH / Telnet Sessions");
        assert_eq!(section_label(SessionKind::Sftp), "(S)FTP Sessions");
        assert_eq!(section_label(SessionKind::Local), "Shell Sessions");

        let groups = vec![
            test_group("g-a", "prod", SessionKind::Ssh, None),
            test_group("g-b", "eu", SessionKind::Telnet, Some("g-a")),
            test_group("g-dangle", "orphan", SessionKind::Ssh, Some("missing")),
            test_group("g-self", "self", SessionKind::Ssh, Some("g-self")),
            test_group("g-ftp", "files", SessionKind::Ftp, None),
        ];
        assert_eq!(
            group_path(&groups, Some("g-b")),
            vec!["prod".to_string(), "eu".to_string()]
        );
        assert_eq!(
            describe_location(&groups, SessionKind::Telnet, Some("g-b")),
            "SSH / Telnet Sessions / prod / eu"
        );
        // Dangling and self-referencing parents fall back to the section root.
        assert_eq!(effective_parent_id(&groups, &groups[2]), None);
        assert_eq!(effective_parent_id(&groups, &groups[3]), None);

        let dangling_profile = test_profile("p", "p", SessionKind::Ssh, Some("g-ftp"));
        assert_eq!(effective_group_id(&groups, &dangling_profile), None);
        let dangling_profile = test_profile("p", "p", SessionKind::Ssh, Some("missing"));
        assert_eq!(effective_group_id(&groups, &dangling_profile), None);
        let shared = test_profile("p", "p", SessionKind::Telnet, Some("g-a"));
        assert_eq!(effective_group_id(&groups, &shared), Some("g-a".into()));
        let files = test_profile("p", "p", SessionKind::Sftp, Some("g-ftp"));
        assert_eq!(effective_group_id(&groups, &files), Some("g-ftp".into()));

        let mut cyclic = vec![
            test_group("g-1", "one", SessionKind::Ssh, Some("g-2")),
            test_group("g-2", "two", SessionKind::Ssh, Some("g-1")),
        ];
        let flattened = flatten_groups(&cyclic, SessionKind::Ssh);
        // Both groups have effective parents pointing at each other, so neither
        // is reachable from the root and the walk remains finite.
        assert!(flattened.is_empty());
        assert_eq!(group_path(&cyclic, Some("g-1")).len(), 2);
        cyclic.clear();
    }

    #[test]
    fn session_panel_builds_sections_sorting_and_collapse() {
        let profiles = vec![
            test_profile("p-z", "Zeta", SessionKind::Ssh, None),
            test_profile("p-a", "alpha", SessionKind::Ssh, None),
            test_profile("p-t", "beta", SessionKind::Telnet, Some("g-tel")),
            test_profile("p-o", "orphan profile", SessionKind::Ssh, Some("missing")),
            test_profile("p-ftp", "files", SessionKind::Ftp, None),
        ];
        let groups = vec![
            test_group("g-b", "folderB", SessionKind::Ssh, None),
            test_group("g-a", "folderA", SessionKind::Ssh, None),
            test_group("g-child", "child", SessionKind::Ssh, Some("g-a")),
            test_group("g-tel", "tel", SessionKind::Telnet, Some("g-a")),
            test_group("g-self", "self", SessionKind::Ssh, Some("g-self")),
            test_group("g-dangle", "orphan", SessionKind::Ssh, Some("missing")),
            test_group("g-ftp", "files group", SessionKind::Ftp, None),
        ];
        let open = HashMap::new();
        let sections = session_panel_sections(&profiles, &groups, "", &open);
        assert_eq!(sections.len(), 4);
        assert_eq!(sections[0].label, "SSH / Telnet Sessions");
        assert!(!sections[0].collapsed);
        assert_eq!(sections[0].count, 4);
        // Shell section always contains the built-in Local Shell entry.
        assert_eq!(sections[3].label, "Shell Sessions");
        assert_eq!(sections[3].count, 1);
        match &sections[3].rows[0] {
            SessionPanelRow::Profile { profile, depth } => {
                assert_eq!(profile.id, "");
                assert_eq!(profile.name, "Local Shell");
                assert_eq!(profile.kind, SessionKind::Local);
                assert_eq!(profile.color.as_deref(), Some("#3fb950"));
                assert_eq!(*depth, 1);
            }
            _ => panic!("expected built-in local shell profile"),
        }

        // Root groups sort A→Z, dangling/self parents still appear at the root,
        // groups come before profiles, and every group starts collapsed.
        let root_groups: Vec<String> = sections[0]
            .rows
            .iter()
            .filter_map(|row| match row {
                SessionPanelRow::Group {
                    group,
                    depth,
                    collapsed,
                    count,
                } => {
                    assert_eq!(*depth, 1);
                    assert!(*collapsed);
                    if group.id == "g-a" {
                        assert_eq!(*count, 1);
                    }
                    Some(group.name.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(root_groups, vec!["folderA", "folderB", "orphan", "self"]);
        let root_profiles: Vec<String> = sections[0]
            .rows
            .iter()
            .filter_map(|row| match row {
                SessionPanelRow::Profile { profile, depth } => {
                    assert_eq!(*depth, 1);
                    Some(profile.name.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(root_profiles, vec!["alpha", "orphan profile", "Zeta"]);

        let mut open = HashMap::new();
        open.insert("group:g-a".to_string(), true);
        let sections = session_panel_sections(&profiles, &groups, "", &open);
        let child_names: Vec<String> = sections[0]
            .rows
            .iter()
            .filter_map(|row| match row {
                SessionPanelRow::Group { group, depth, .. } if *depth == 2 => {
                    Some(group.name.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(child_names, vec!["child", "tel"]);

        // Explicitly closing a kind hides its rows but keeps its total count.
        let mut open = HashMap::new();
        open.insert("kind:ssh".to_string(), false);
        let sections = session_panel_sections(&profiles, &groups, "", &open);
        assert!(sections[0].collapsed);
        assert_eq!(sections[0].count, 4);
    }

    #[test]
    fn session_panel_filter_ignores_collapse_and_hides_empty_groups() {
        let profiles = vec![
            test_profile("p-a", "alpha", SessionKind::Ssh, Some("g-a")),
            test_profile("p-b", "beta", SessionKind::Telnet, Some("g-a")),
            test_profile("p-c", "gamma", SessionKind::Ssh, None),
        ];
        let groups = vec![
            test_group("g-a", "folder", SessionKind::Ssh, None),
            test_group("g-empty", "empty", SessionKind::Ssh, None),
            test_group("g-ftp", "files", SessionKind::Ftp, None),
        ];
        let mut open = HashMap::new();
        open.insert("kind:ssh".to_string(), false);
        open.insert("group:g-a".to_string(), false);

        let sections = session_panel_sections(&profiles, &groups, "  ALPHA ", &open);
        assert_eq!(sections[0].count, 1);
        assert!(!sections[0].collapsed);
        assert_eq!(sections[0].rows.len(), 2);
        match &sections[0].rows[0] {
            SessionPanelRow::Group {
                group,
                collapsed,
                count,
                ..
            } => {
                assert_eq!(group.id, "g-a");
                assert!(!*collapsed);
                assert_eq!(*count, 1);
            }
            _ => panic!("expected folder row"),
        }
        match &sections[0].rows[1] {
            SessionPanelRow::Profile { profile, depth } => {
                assert_eq!(profile.name, "alpha");
                assert_eq!(*depth, 2);
            }
            _ => panic!("expected matching profile"),
        }
        assert!(sections.iter().skip(1).all(|section| section.count == 0));

        // Built-in Local Shell is filterable by its English name.
        let sections = session_panel_sections(&profiles, &groups, "local", &open);
        assert_eq!(sections[3].count, 1);
        assert!(sections[3].rows.iter().any(
            |row| matches!(row, SessionPanelRow::Profile { profile, .. } if profile.id.is_empty())
        ));
    }

    #[test]
    fn delete_group_counts_cover_subtree_and_scoped_commands() {
        let groups = vec![
            test_group("g-root", "root", SessionKind::Ssh, None),
            test_group("g-child", "child", SessionKind::Telnet, Some("g-root")),
            test_group("g-other", "other", SessionKind::Ssh, None),
            test_group("g-ftp", "files", SessionKind::Ftp, Some("g-root")),
        ];
        let profiles = vec![
            test_profile("p1", "one", SessionKind::Ssh, Some("g-child")),
            test_profile("p2", "two", SessionKind::Telnet, Some("g-root")),
            test_profile("p3", "three", SessionKind::Ssh, Some("g-other")),
            test_profile("p4", "four", SessionKind::Sftp, Some("g-ftp")),
        ];
        let commands = vec![
            test_command(CommandScope::Group {
                id: "g-root".into(),
            }),
            test_command(CommandScope::Group {
                id: "g-child".into(),
            }),
            test_command(CommandScope::Group {
                id: "g-other".into(),
            }),
            test_command(CommandScope::Profile { id: "p1".into() }),
            test_command(CommandScope::Profile { id: "p2".into() }),
            test_command(CommandScope::Profile { id: "p3".into() }),
            test_command(CommandScope::Profile { id: "p4".into() }),
            test_command(CommandScope::Global),
            test_command(CommandScope::Kind {
                kind: SessionKind::Ssh,
            }),
        ];
        assert_eq!(
            delete_group_counts(&groups, &profiles, &commands, "g-root"),
            (2, 4)
        );
        assert_eq!(
            delete_group_counts(&groups, &profiles, &commands, "g-child"),
            (1, 2)
        );
        assert_eq!(
            delete_group_counts(&groups, &profiles, &commands, "g-other"),
            (1, 2)
        );
        assert_eq!(scoped_commands_for_profile(&commands, "p1"), 1);
        assert_eq!(scoped_commands_for_profile(&commands, "missing"), 0);
        assert_eq!(
            group_delete_consequence("en", 0, 0),
            "It contains no sessions."
        );
        assert_eq!(
            group_delete_consequence("en", 2, 1),
            "Its subgroups, 2 sessions and 1 saved Sender command will be deleted with it. This cannot be undone."
        );
        assert_eq!(
            group_delete_consequence("en", 1, 0),
            "Its subgroups, 1 session will be deleted with it. This cannot be undone."
        );
    }

    #[test]
    fn device_snapped_matches_gpui_layout_rounding() {
        // GPUI rounds half-way values toward zero, so 17.5px rows lay out as
        // 17px and mouse mapping must use the same height.
        assert_eq!(device_snapped(17.5, 1.0), 17.0);
        assert_eq!(device_snapped(17.6, 1.0), 18.0);
        assert_eq!(device_snapped(8.4, 1.0), 8.0);
        assert_eq!(device_snapped(17.5, 1.25), 17.6);
        assert_eq!(device_snapped(17.5 * 1.25, 1.25), 21.6);
        assert_eq!(device_snapped(17.5, 0.0), 17.0);
    }

    #[test]
    fn field_parts_insert_preedit_at_the_cursor() {
        assert_eq!(
            split_field_parts("abcd", 2, Some("ni\nhao")),
            ("ab".into(), "ni hao".into(), "cd".into())
        );
        assert_eq!(
            split_field_parts("ab", 99, None),
            ("ab".into(), String::new(), String::new())
        );
        assert_eq!(
            split_field_parts("", 0, Some("zhong")),
            (String::new(), "zhong".into(), String::new())
        );
    }

    #[test]
    fn remote_drag_staging_wakes_for_success_and_failure() {
        let entry = RemoteDragStaging::new(PathBuf::from("/tmp/staged"), "id".into());
        assert_eq!(entry.state(), RemoteDragState::Downloading);
        entry.finish(true);
        assert_eq!(entry.state(), RemoteDragState::Ready);
        assert_eq!(entry.wait_ready(), Some(PathBuf::from("/tmp/staged")));

        let failed = RemoteDragStaging::new(PathBuf::from("/tmp/staged"), "id".into());
        failed.finish(false);
        assert_eq!(failed.state(), RemoteDragState::Failed);
        assert_eq!(failed.wait_ready(), None);
    }
}
