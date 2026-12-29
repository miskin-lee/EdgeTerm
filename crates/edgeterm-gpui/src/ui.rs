//! Root shell: menu bar, session panel, workspace frame, status bar and the
//! menu/overlay layering. Terminal, file and dialog rendering live in the
//! sibling `ui_*` modules.

use std::cell::Cell;

use edgeterm_core::model::{SessionGroup, SessionKind, SessionProfile};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementInputHandler, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, SharedString, Stateful, Window, WindowControlArea, canvas, div,
    px, rgb,
};

use crate::panel_dock::{DockSlot, PanelName};
use crate::state::{
    ConnState, ContextAction, ContextItem, ContextMark, ContextMenu, EdgeTermApp, FocusKind,
    GutterMode, MENU_H, MenuAction, MenuId, SessionPanelRow,
};
use crate::theme::{Theme, ThemeMode};

thread_local! {
    static CLICK_ID: Cell<usize> = const { Cell::new(1) };
}

/// Reset the per-frame element-id sequence at the start of each root render.
/// Assigning deterministic sequential ids keeps hover/click state stable from
/// frame to frame as long as the element tree structure is unchanged.
pub fn reset_click_ids() {
    CLICK_ID.with(|counter| counter.set(1));
}

pub(crate) fn next_click_id() -> usize {
    CLICK_ID.with(|counter| {
        let id = counter.get();
        counter.set(id + 1);
        id
    })
}

/// Adds click listeners to plain `Div`s by assigning a fresh element id, which
/// GPUI's stateful interactivity requires before `on_click` is available.
pub trait ClickExt {
    type Output: IntoElement;
    fn clickable(
        self,
        listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self::Output;
}

impl ClickExt for Div {
    type Output = Stateful<Div>;

    fn clickable(
        self,
        listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self::Output {
        self.id(next_click_id()).on_click(listener)
    }
}

impl ClickExt for Stateful<Div> {
    type Output = Stateful<Div>;

    fn clickable(
        self,
        listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self::Output {
        self.on_click(listener)
    }
}

pub fn ui_button(label: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .px_2()
        .py_1()
        .rounded_sm()
        .bg(rgb(theme.bg_field))
        .border_1()
        .border_color(rgb(theme.border))
        .text_color(rgb(theme.fg))
        .text_size(px(12.0))
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(theme.bg_hover)))
        .child(label.into())
}

pub fn accent_button(label: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .px_3()
        .py_1()
        .rounded_sm()
        .bg(rgb(theme.accent))
        .text_color(rgb(theme.accent_contrast))
        .text_size(px(12.0))
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(theme.accent_soft)))
        .child(label.into())
}

pub fn small_button(label: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .px_1()
        .rounded_sm()
        .text_color(rgb(theme.fg_dim))
        .text_size(px(11.0))
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(theme.bg_hover)).text_color(rgb(theme.fg)))
        .child(label.into())
}

pub fn icon_button(path: &'static str, theme: Theme) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(22.0))
        .rounded_sm()
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(theme.bg_hover)))
        .child(
            gpui::svg()
                .path(path)
                .size(px(14.0))
                .text_color(rgb(theme.fg_dim)),
        )
}

pub fn dot(color: u32) -> Div {
    div()
        .flex_shrink_0()
        .size(px(7.0))
        .rounded_full()
        .bg(rgb(color))
}

pub fn muted(text: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .text_color(rgb(theme.fg_dim))
        .text_size(px(11.0))
        .truncate()
        .child(text.into())
}

struct TipView {
    text: SharedString,
    theme: Theme,
}

impl Render for TipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(self.theme.menu_bg))
            .border_1()
            .border_color(rgb(self.theme.menu_border))
            .text_color(rgb(self.theme.fg))
            .text_size(px(11.0))
            .child(self.text.clone())
    }
}

pub(crate) fn tip(
    text: impl Into<SharedString>,
    theme: Theme,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_window, cx| {
        cx.new(|_| TipView {
            text: text.clone(),
            theme,
        })
        .into()
    }
}

fn context_item(label: impl Into<String>, action: ContextAction) -> ContextItem {
    ContextItem {
        label: label.into(),
        shortcut: None,
        disabled: false,
        action,
        separator: false,
        checked: None,
        mark: None,
        children: Vec::new(),
        indent: 0,
        ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
    }
}

fn context_radio(
    label: impl Into<String>,
    action: ContextAction,
    checked: bool,
    indent: usize,
) -> ContextItem {
    ContextItem {
        label: label.into(),
        shortcut: None,
        disabled: false,
        action,
        separator: false,
        checked: Some(checked),
        mark: Some(ContextMark::Radio),
        children: Vec::new(),
        indent,
        ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
    }
}

fn menu_button(
    label: SharedString,
    id: MenuId,
    theme: Theme,
    open: bool,
    cx: &mut Context<EdgeTermApp>,
) -> Stateful<Div> {
    let bg = if open {
        theme.bg_active
    } else {
        theme.bg_panel
    };
    div()
        .id(next_click_id())
        .px_2()
        .h(px(MENU_H))
        .flex()
        .items_center()
        .rounded_sm()
        .bg(rgb(bg))
        .text_color(rgb(theme.fg))
        .text_size(px(12.0))
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(theme.bg_hover)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _, cx| cx.stop_propagation()),
        )
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            if *hovered
                && this.open_menu.is_some()
                && this.open_menu != Some(id)
                && this.dialog.is_none()
            {
                this.open_menu = Some(id);
                this.open_submenu = None;
                cx.notify();
            }
        }))
        .clickable(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.open_menu = if this.open_menu == Some(id) {
                None
            } else {
                Some(id)
            };
            this.open_submenu = None;
            this.context_menu = None;
            cx.notify();
        }))
        .child(label.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuMark {
    Check,
    Radio,
}

#[derive(Clone)]
struct MenuEntry {
    label: SharedString,
    action: Option<MenuAction>,
    shortcut: Option<String>,
    checked: Option<bool>,
    mark: Option<MenuMark>,
    disabled: bool,
    separator: bool,
    children: Vec<MenuEntry>,
}

fn entry(label: impl Into<SharedString>, action: MenuAction) -> MenuEntry {
    MenuEntry {
        label: label.into(),
        action: Some(action),
        shortcut: None,
        checked: None,
        mark: None,
        disabled: false,
        separator: false,
        children: Vec::new(),
    }
}

fn check_entry(label: impl Into<SharedString>, action: MenuAction, checked: bool) -> MenuEntry {
    MenuEntry {
        label: label.into(),
        action: Some(action),
        shortcut: None,
        checked: Some(checked),
        mark: Some(MenuMark::Check),
        disabled: false,
        separator: false,
        children: Vec::new(),
    }
}

fn radio_entry(label: impl Into<SharedString>, action: MenuAction, checked: bool) -> MenuEntry {
    MenuEntry {
        label: label.into(),
        action: Some(action),
        shortcut: None,
        checked: Some(checked),
        mark: Some(MenuMark::Radio),
        disabled: false,
        separator: false,
        children: Vec::new(),
    }
}

fn submenu(label: impl Into<SharedString>, children: Vec<MenuEntry>) -> MenuEntry {
    MenuEntry {
        label: label.into(),
        action: None,
        shortcut: None,
        checked: None,
        mark: None,
        disabled: false,
        separator: false,
        children,
    }
}

fn sep() -> MenuEntry {
    MenuEntry {
        label: "".into(),
        action: None,
        shortcut: None,
        checked: None,
        mark: None,
        disabled: false,
        separator: true,
        children: Vec::new(),
    }
}

impl MenuEntry {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl EdgeTermApp {
    fn active_has_terminal(&self) -> bool {
        self.active_session()
            .map(|session| {
                !session.is_file_session()
                    && matches!(
                        session.state,
                        crate::state::ConnState::Connected | crate::state::ConnState::Connecting
                    )
            })
            .unwrap_or(false)
    }

    fn menu_entries(&self, menu: MenuId) -> Vec<MenuEntry> {
        let shortcuts = &self.settings.shortcuts;
        let with_shortcut = |mut e: MenuEntry, id: &str| {
            e.shortcut = Some(shortcuts.label(id)).filter(|s| !s.is_empty());
            e
        };
        let active_id = self.active_session_id();
        let active_state = self.active_session().map(|s| s.state);
        let active_is_file = self.active_is_file_session();
        let can_reveal = self
            .active_session()
            .map(|session| {
                !(session.profile.kind == SessionKind::Ssh && !session.supports_remote_files())
            })
            .unwrap_or(false);
        let gutter = match (
            self.settings.show_line_numbers,
            self.settings.show_timestamps,
        ) {
            (true, true) => GutterMode::Both,
            (true, false) => GutterMode::Line,
            (false, true) => GutterMode::Time,
            (false, false) => GutterMode::Off,
        };
        let mut out = Vec::new();
        match menu {
            MenuId::Session => {
                out.push(with_shortcut(
                    entry(self.tr("New Session..."), MenuAction::NewSession),
                    "newSession",
                ));
                out.push(sep());
                out.push(with_shortcut(
                    entry(self.tr("Previous Session"), MenuAction::PrevTab),
                    "prevTab",
                ));
                out.push(with_shortcut(
                    entry(self.tr("Next Session"), MenuAction::NextTab),
                    "nextTab",
                ));
                out.push(with_shortcut(
                    entry(self.tr("Previous Pane"), MenuAction::PrevPane),
                    "prevPane",
                ));
                out.push(with_shortcut(
                    entry(self.tr("Next Pane"), MenuAction::NextPane),
                    "nextPane",
                ));
                out.push(sep());
                let reconnect = matches!(
                    active_state,
                    Some(crate::state::ConnState::Closed | crate::state::ConnState::Error)
                );
                let connection_entry = if reconnect {
                    entry(self.tr("Reconnect Session"), MenuAction::Reconnect)
                } else {
                    entry(self.tr("Disconnect Session"), MenuAction::Disconnect)
                }
                .disabled(active_id.is_none());
                out.push(connection_entry);
                out.push(
                    with_shortcut(
                        entry(self.tr("Close Session"), MenuAction::CloseSession),
                        "closeSession",
                    )
                    .disabled(active_id.is_none()),
                );
                out.push(submenu(
                    self.tr("File Transfer"),
                    vec![
                        entry(self.tr("Send via XMODEM..."), MenuAction::XmodemSend(128))
                            .disabled(!self.active_has_terminal()),
                        entry(
                            self.tr("Send via XMODEM-1K..."),
                            MenuAction::XmodemSend(1024),
                        )
                        .disabled(!self.active_has_terminal()),
                        entry(self.tr("Receive via XMODEM..."), MenuAction::XmodemReceive)
                            .disabled(!self.active_has_terminal()),
                        entry(self.tr("Cancel Transfer"), MenuAction::CancelTransfer)
                            .disabled(!self.active_has_terminal()),
                    ],
                ));
                out.push(sep());
                out.push(submenu(
                    self.tr("Timestamp & Line"),
                    vec![
                        radio_entry(
                            self.tr("Timestamp + Line Number"),
                            MenuAction::Gutter(GutterMode::Both),
                            gutter == GutterMode::Both,
                        ),
                        radio_entry(
                            self.tr("Line Number Only"),
                            MenuAction::Gutter(GutterMode::Line),
                            gutter == GutterMode::Line,
                        ),
                        radio_entry(
                            self.tr("Timestamp Only"),
                            MenuAction::Gutter(GutterMode::Time),
                            gutter == GutterMode::Time,
                        ),
                        radio_entry(
                            self.tr("No Gutter"),
                            MenuAction::Gutter(GutterMode::Off),
                            gutter == GutterMode::Off,
                        ),
                    ],
                ));
                out.push(sep());
                out.push(entry(
                    self.tr("Export Sessions..."),
                    MenuAction::ExportSessions,
                ));
                out.push(entry(
                    self.tr("Import Sessions..."),
                    MenuAction::ImportSessions,
                ));
                out.push(entry(
                    self.tr("Import OpenSSH Config..."),
                    MenuAction::ImportSshConfig,
                ));
            }
            MenuId::Edit => {
                out.push(with_shortcut(
                    entry(self.tr("Copy"), MenuAction::Copy),
                    "copy",
                ));
                out.push(with_shortcut(
                    entry(self.tr("Paste"), MenuAction::Paste),
                    "paste",
                ));
                out.push(with_shortcut(
                    entry(self.tr("Select All"), MenuAction::SelectAll),
                    "selectAll",
                ));
                out.push(sep());
                out.push(check_entry(
                    self.tr("Copy on Select"),
                    MenuAction::ToggleCopyOnSelect,
                    self.settings.copy_on_select,
                ));
                out.push(check_entry(
                    self.tr("Warn Before Multi-line Paste"),
                    MenuAction::TogglePasteWarning,
                    self.settings.paste_warning,
                ));
                out.push(submenu(
                    self.tr("Programs Can Set Clipboard"),
                    vec![
                        radio_entry(
                            self.tr("Ask"),
                            MenuAction::ProgramClipboard("ask"),
                            self.settings.program_clipboard == "ask",
                        ),
                        radio_entry(
                            self.tr("Allow"),
                            MenuAction::ProgramClipboard("allow"),
                            self.settings.program_clipboard == "allow",
                        ),
                        radio_entry(
                            self.tr("Deny"),
                            MenuAction::ProgramClipboard("deny"),
                            self.settings.program_clipboard == "deny",
                        ),
                    ],
                ));
                #[cfg(not(target_os = "macos"))]
                {
                    out.push(submenu(
                        self.tr("Right Click"),
                        vec![
                            radio_entry(
                                self.tr("Show Menu"),
                                MenuAction::RightClick("menu"),
                                self.settings.right_click == "menu",
                            ),
                            radio_entry(
                                self.tr(if self.settings.copy_on_select {
                                    "Paste"
                                } else {
                                    "Copy or Paste"
                                }),
                                MenuAction::RightClick("copyPaste"),
                                self.settings.right_click == "copyPaste",
                            ),
                        ],
                    ));
                }
                out.push(sep());
                out.push(with_shortcut(
                    entry(self.tr("Clear Buffer"), MenuAction::ClearBuffer),
                    "clear",
                ));
                out.push(sep());
                out.push(check_entry(
                    self.tr("Command Suggestions"),
                    MenuAction::ToggleSuggestions,
                    self.settings.suggestions_enabled,
                ));
                out.push(entry(
                    self.tr("Clear Command History..."),
                    MenuAction::ClearHistory,
                ));
            }
            MenuId::Search => {
                out.push(with_shortcut(
                    entry(self.tr("Find..."), MenuAction::Find),
                    "find",
                ));
                out.push(with_shortcut(
                    entry(self.tr("Find Next"), MenuAction::FindNext),
                    "findNext",
                ));
            }
            MenuId::View => {
                out.push(with_shortcut(
                    check_entry(
                        self.tr("Session"),
                        MenuAction::ToggleSessionsPanel,
                        self.settings.show_session_panel,
                    ),
                    "panelSessions",
                ));
                out.push(with_shortcut(
                    check_entry(
                        self.tr("Filer"),
                        MenuAction::ToggleFilerPanel,
                        self.settings.show_filer_panel,
                    ),
                    "panelFiler",
                ));
                out.push(with_shortcut(
                    check_entry(
                        self.tr("Sender"),
                        MenuAction::ToggleSenderPanel,
                        self.settings.show_sender_panel,
                    ),
                    "panelSender",
                ));
                out.push(with_shortcut(
                    check_entry(
                        self.tr("Monitor"),
                        MenuAction::ToggleMonitorPanel,
                        self.settings.show_monitor_panel,
                    ),
                    "panelMonitor",
                ));
                let mut layout_entries = Vec::new();
                for (index, panel) in PanelName::ALL.into_iter().enumerate() {
                    if index > 0 {
                        layout_entries.push(sep());
                    }
                    for dock in DockSlot::ALL {
                        let label = self.tr_args(
                            "{panel} on {dock}",
                            &[
                                ("panel", self.tr(panel.label())),
                                ("dock", self.tr(dock.label())),
                            ],
                        );
                        layout_entries.push(radio_entry(
                            label,
                            MenuAction::MovePanel(panel, dock),
                            self.settings.dock_of(panel) == dock,
                        ));
                    }
                }
                layout_entries.push(sep());
                layout_entries.push(entry(
                    self.tr("Reset Panel Layout"),
                    MenuAction::ResetPanelLayout,
                ));
                out.push(submenu(self.tr("Panel Layout"), layout_entries));
                out.push(sep());
                out.push(
                    with_shortcut(
                        entry(self.tr("Split Right"), MenuAction::SplitRight),
                        "splitRight",
                    )
                    .disabled(active_id.is_none()),
                );
                out.push(
                    with_shortcut(
                        entry(self.tr("Split Down"), MenuAction::SplitDown),
                        "splitDown",
                    )
                    .disabled(active_id.is_none()),
                );
                out.push(sep());
                out.push(
                    with_shortcut(
                        entry(
                            self.tr("Reveal Working Directory in Filer"),
                            MenuAction::RevealCwd,
                        ),
                        "revealCwd",
                    )
                    .disabled(!can_reveal || active_is_file),
                );
                out.push(sep());
                out.push(submenu(
                    self.tr("Theme"),
                    ThemeMode::ALL
                        .into_iter()
                        .map(|mode| {
                            radio_entry(
                                self.tr(mode.label()),
                                MenuAction::Theme(mode),
                                self.settings.theme == mode,
                            )
                        })
                        .collect(),
                ));
                out.push(submenu(
                    self.tr("Language"),
                    crate::i18n::available_languages()
                        .into_iter()
                        .map(|language| {
                            radio_entry(
                                language.label,
                                MenuAction::Language(language.code),
                                self.settings.ui_language() == language.code,
                            )
                        })
                        .collect(),
                ));
                out.push(sep());
                out.push(check_entry(
                    self.tr("Confirm Before Quitting"),
                    MenuAction::ToggleQuitConfirm,
                    self.settings.quit_confirm,
                ));
                out.push(entry(self.tr("Display Settings..."), MenuAction::Settings));
                out.push(entry(
                    self.tr("Keyboard Shortcuts..."),
                    MenuAction::Shortcuts,
                ));
            }
            MenuId::Help => {
                out.push(entry(self.tr("Tutorial"), MenuAction::Tutorial));
                out.push(entry(
                    self.tr("Check for Updates..."),
                    MenuAction::CheckUpdates,
                ));
                out.push(sep());
                out.push(entry(
                    self.tr("Export Settings..."),
                    MenuAction::ExportSettings,
                ));
                out.push(entry(
                    self.tr("Import Settings..."),
                    MenuAction::ImportSettings,
                ));
                out.push(sep());
                out.push(entry(
                    self.tr("Restore Default Settings..."),
                    MenuAction::RestoreDefaultSettings,
                ));
                out.push(sep());
                out.push(entry(self.tr("About EdgeTerm"), MenuAction::About));
            }
        }
        out
    }

    fn render_menu_list(
        &self,
        entries: &[MenuEntry],
        theme: Theme,
        in_submenu: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let show_check = entries.iter().any(|entry| entry.checked.is_some());
        let mut elements = Vec::new();
        for (index, item) in entries.iter().enumerate() {
            if item.separator {
                elements.push(
                    div()
                        .h(px(1.0))
                        .my_1()
                        .mx_2()
                        .bg(rgb(theme.border))
                        .into_any_element(),
                );
                continue;
            }
            if !item.children.is_empty() {
                let open = self.open_submenu == Some(index);
                let fg = if item.disabled {
                    theme.fg_faint
                } else {
                    theme.fg
                };
                let mut row = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .text_size(px(12.0))
                    .text_color(rgb(fg))
                    .when(open, |d| d.bg(rgb(theme.bg_active)))
                    .when(!item.disabled, |d| d.cursor_pointer())
                    .when(!item.disabled, |d| {
                        d.hover(move |style| style.bg(rgb(theme.bg_hover)))
                    });
                if show_check {
                    row = row.child(div().w(px(14.0)));
                }
                row = row.child(div().flex_grow(1.0).child(self.tr(&item.label).to_string()));
                row = row.child(
                    div()
                        .text_color(rgb(theme.fg_faint))
                        .text_size(px(11.0))
                        .child("›"),
                );
                let sub_index = index;
                let wrapper = div()
                    .id(next_click_id())
                    .relative()
                    .child(row)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.open_submenu != Some(sub_index) {
                            this.open_submenu = Some(sub_index);
                            cx.notify();
                        }
                    }));
                elements.push(wrapper.into_any_element());
                continue;
            }
            let disabled = item.disabled;
            let fg = if disabled { theme.fg_faint } else { theme.fg };
            let mut row = div()
                .id(next_click_id())
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .text_size(px(12.0))
                .text_color(rgb(fg))
                .when(!in_submenu, |d| {
                    d.on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if *hovered && this.open_submenu.is_some() {
                            this.open_submenu = None;
                            cx.notify();
                        }
                    }))
                })
                .when(!disabled, |d| d.cursor_pointer());
            if show_check {
                let mark = match (&item.mark, item.checked) {
                    (Some(MenuMark::Radio), Some(true)) => "●",
                    (_, Some(true)) => "✓",
                    _ => "",
                };
                row = row.child(div().w(px(14.0)).text_color(rgb(theme.accent)).child(mark));
            }
            row = row.child(div().flex_grow(1.0).child(self.tr(&item.label).to_string()));
            if let Some(shortcut) = &item.shortcut {
                row = row.child(
                    div()
                        .text_color(rgb(theme.fg_faint))
                        .text_size(px(11.0))
                        .child(shortcut.clone()),
                );
            }
            if let Some(action) = item.action.filter(|_| !disabled) {
                elements.push(
                    row.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .hover(move |style| style.bg(rgb(theme.bg_hover)))
                    .clickable(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.perform_menu_action(action, cx);
                    }))
                    .into_any_element(),
                );
            } else {
                elements.push(row.into_any_element());
            }
        }
        elements
    }

    fn render_menu_panel(
        &self,
        entries: &[MenuEntry],
        theme: Theme,
        in_submenu: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut panel = div()
            .min_w(px(230.0))
            .max_h(px((self.window_size.1 - MENU_H - 12.0).max(120.0)))
            .overflow_hidden()
            .py_1()
            .rounded_sm()
            .bg(rgb(theme.menu_bg))
            .border_1()
            .border_color(rgb(theme.menu_border))
            .shadow_lg()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            );
        for row in self.render_menu_list(entries, theme, in_submenu, cx) {
            panel = panel.child(row);
        }
        panel
    }

    fn render_menu_bar(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let mut bar = div()
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(MENU_H))
            .bg(rgb(theme.bg_panel))
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .mr_2()
                    .text_color(rgb(theme.accent))
                    .text_size(px(13.0))
                    .font_weight(gpui::FontWeight::BOLD)
                    .child("EdgeTerm"),
            );
        let menus = [
            (self.tr("Session").to_string(), MenuId::Session),
            (self.tr("Edit").to_string(), MenuId::Edit),
            (self.tr("Search").to_string(), MenuId::Search),
            (self.tr("View").to_string(), MenuId::View),
            (self.tr("Help").to_string(), MenuId::Help),
        ];
        for (label, id) in menus {
            let open = self.open_menu == Some(id);
            let anchors = self.menu_anchors.clone();
            let wrapper = div()
                .relative()
                .child(menu_button(label.into(), id, theme, open, cx))
                .on_children_prepainted(move |bounds, _, _| {
                    if let Some(bounds) = bounds.first().copied() {
                        anchors.lock().insert(id, bounds);
                    }
                });
            bar = bar.child(wrapper);
        }
        // The empty stretch of the menu bar doubles as the title bar: dragging
        // it moves the window, double-clicking maximizes it, as on Tauri.
        // Windows resolves drag/snap/double-click from the control area; the
        // pointer handlers cover the platforms where `start_window_move` is
        // implemented (Linux/macOS).
        bar = bar.child(
            div()
                .id("titlebar-drag")
                .window_control_area(WindowControlArea::Drag)
                .flex_grow(1.0)
                .h_full()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, event: &gpui::MouseDownEvent, window, _| {
                        if event.click_count == 2 {
                            window.zoom_window();
                        } else {
                            window.start_window_move();
                        }
                    }),
                ),
        );
        let title = self
            .active_session()
            .map(|session| format!("{} — {}", session.title(), session.address()))
            .unwrap_or_else(|| "EdgeTerm".to_string());
        bar = bar.child(
            div()
                .text_color(rgb(theme.fg_dim))
                .text_size(px(11.0))
                .truncate()
                .child(title),
        );
        // Window buttons are drawn here only where the platform leaves the
        // title bar to the app.
        #[cfg(not(target_os = "macos"))]
        {
            let button = |label: &'static str, theme: Theme| {
                div()
                    .id(gpui::SharedString::from(format!("window-btn-{label}")))
                    .w(px(30.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(12.0))
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgb(theme.bg_hover)).text_color(rgb(theme.fg)))
                    .child(label)
            };
            bar = bar
                .child(
                    button("—", theme)
                        .mr_1()
                        .window_control_area(WindowControlArea::Min)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, window, cx| {
                                cx.stop_propagation();
                                window.minimize_window();
                            }),
                        )
                        .tooltip(tip(self.tr("Minimize").to_string(), theme)),
                )
                .child(
                    button("▢", theme)
                        .mr_1()
                        .window_control_area(WindowControlArea::Max)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, window, cx| {
                                cx.stop_propagation();
                                window.zoom_window();
                            }),
                        )
                        .tooltip(tip(self.tr("Maximize").to_string(), theme)),
                )
                .child(
                    button("✕", theme)
                        .window_control_area(WindowControlArea::Close)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _window, cx| {
                                cx.stop_propagation();
                                this.request_quit(cx);
                            }),
                        )
                        .tooltip(tip(self.tr("Close").to_string(), theme)),
                );
        }
        bar
    }

    pub fn local_shell_context_menu(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let connect = self.tr("Connect").to_string();
        self.context_menu = Some(ContextMenu {
            x,
            y,
            items: vec![context_item(connect, ContextAction::OpenLocalShell)],
            align_right: false,
        });
        self.context_submenu = None;
        cx.notify();
    }

    pub fn profile_context_menu(&mut self, id: String, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(profile) = self.profiles.iter().find(|p| p.id == id).cloned() else {
            return;
        };
        if profile.id.is_empty() {
            self.local_shell_context_menu(x, y, cx);
            return;
        }
        let connect = context_item(
            self.tr("Connect").to_string(),
            ContextAction::ProfileConnect(id.clone()),
        );
        let edit = context_item(
            self.tr("Edit…").to_string(),
            ContextAction::ProfileEdit(id.clone()),
        );
        let duplicate = context_item(
            self.tr("Duplicate").to_string(),
            ContextAction::ProfileDuplicate(id.clone()),
        );

        let current = crate::state::effective_group_id(&self.groups, &profile);
        let section = self
            .tr(crate::state::section_label(profile.kind))
            .to_string();
        let mut choices = vec![context_radio(
            self.tr_args("{section} (no group)", &[("section", &section)]),
            ContextAction::ProfileMove(id.clone(), None),
            current.is_none(),
            0,
        )];
        let nodes = crate::state::flatten_groups(&self.groups, profile.kind);
        if nodes.is_empty() {
            let mut empty = context_item(self.tr("No groups yet").to_string(), ContextAction::Copy);
            empty.disabled = true;
            choices.push(empty);
        } else {
            choices.push(ContextItem::separator());
            for (group, depth) in nodes {
                let checked = current.as_deref() == Some(group.id.as_str());
                choices.push(context_radio(
                    group.name,
                    ContextAction::ProfileMove(id.clone(), Some(group.id)),
                    checked,
                    depth,
                ));
            }
        }
        let move_to_group = ContextItem {
            label: self.tr("Move to Group").to_string(),
            shortcut: None,
            disabled: false,
            action: ContextAction::Copy,
            separator: false,
            checked: None,
            mark: None,
            children: choices,
            indent: 0,
            ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
        };
        let delete = context_item(
            self.tr("Delete…").to_string(),
            ContextAction::ProfileDelete(id),
        );
        self.context_menu = Some(ContextMenu {
            x,
            y,
            items: vec![
                connect,
                edit,
                duplicate,
                move_to_group,
                ContextItem::separator(),
                delete,
            ],
            align_right: false,
        });
        self.context_submenu = None;
        cx.notify();
    }

    pub fn group_context_menu(&mut self, id: String, x: f32, y: f32, cx: &mut Context<Self>) {
        if !self.groups.iter().any(|g| g.id == id) {
            return;
        }
        let items = vec![
            context_item(
                self.tr("New Session…").to_string(),
                ContextAction::GroupNewProfile(id.clone()),
            ),
            context_item(
                self.tr("New Subgroup…").to_string(),
                ContextAction::GroupNewSubgroup(id.clone()),
            ),
            ContextItem::separator(),
            context_item(
                self.tr("Rename Group…").to_string(),
                ContextAction::GroupEdit(id.clone()),
            ),
            context_item(
                self.tr("Delete Group…").to_string(),
                ContextAction::GroupDelete(id),
            ),
        ];
        self.context_menu = Some(ContextMenu {
            x,
            y,
            items,
            align_right: false,
        });
        self.context_submenu = None;
        cx.notify();
    }

    pub fn kind_context_menu(&mut self, kind: SessionKind, x: f32, y: f32, cx: &mut Context<Self>) {
        let mut items = vec![context_item(
            self.tr("New Group…").to_string(),
            ContextAction::KindNewGroup(kind),
        )];
        if crate::state::group_category(kind) == SessionKind::Ssh {
            items.push(ContextItem::separator());
            items.push(context_item(
                self.tr("Import OpenSSH Config…").to_string(),
                ContextAction::KindImportSshConfig,
            ));
        }
        self.context_menu = Some(ContextMenu {
            x,
            y,
            items,
            align_right: false,
        });
        self.context_submenu = None;
        cx.notify();
    }

    fn render_session_group_row(
        &self,
        group: &SessionGroup,
        depth: usize,
        count: usize,
        collapsed: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("group:{}", group.id);
        let menu_id = group.id.clone();
        let location = crate::state::describe_location(&self.groups, group.kind, Some(&group.id));
        let tooltip = self.tr_args(
            "{location} · right-click for options",
            &[("location", location.as_str())],
        );
        let caret = if collapsed { "▸" } else { "▾" };
        let folder = if collapsed { "📁" } else { "📂" };
        div()
            .id(next_click_id())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .mx(px(6.0))
            .my(px(1.0))
            .py(px(3.0))
            .pr(px(6.0))
            .pl(px(6.0 + 18.0 * depth as f32))
            .rounded_sm()
            .cursor_pointer()
            .tooltip(tip(tooltip, theme))
            .hover(move |style| style.bg(rgb(theme.bg_hover)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.toggle_tree_node(&key, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.group_context_menu(
                        menu_id.clone(),
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                }),
            )
            .child(
                div()
                    .w(px(12.0))
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(10.0))
                    .child(caret),
            )
            .child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(folder),
            )
            .child(
                div()
                    .flex_grow(1.0)
                    .min_w(px(0.0))
                    .truncate()
                    .text_color(rgb(theme.fg))
                    .text_size(px(12.0))
                    .child(group.name.clone()),
            )
            .child(
                div()
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(10.0))
                    .child(count.to_string()),
            )
            .into_any_element()
    }

    fn render_session_profile_row(
        &self,
        profile: &SessionProfile,
        depth: usize,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_builtin = profile.id.is_empty();
        let color = profile
            .color
            .as_deref()
            .and_then(crate::state::color_hex_to_u32)
            .or_else(|| {
                let seed = if is_builtin {
                    profile.name.as_str()
                } else {
                    profile.id.as_str()
                };
                crate::state::color_hex_to_u32(crate::state::color_for_session(seed))
            })
            .unwrap_or(theme.fg_faint);
        let label = if is_builtin {
            self.tr(&profile.name).to_string()
        } else {
            profile.name.clone()
        };
        let jump_name = profile
            .jump_profile_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .and_then(|jump_id| {
                self.profiles
                    .iter()
                    .find(|p| !p.id.is_empty() && p.id == jump_id)
                    .map(|p| p.name.clone())
            });
        let mut target = if profile.kind == SessionKind::Local {
            self.tr("default shell").to_string()
        } else {
            crate::state::profile_target(self.lang(), profile, None)
        };
        if let Some(jump_name) = jump_name {
            target.push_str(&self.tr_args(" via {name}", &[("name", jump_name.as_str())]));
        }
        let open_id = profile.id.clone();
        let menu_id = profile.id.clone();
        let edit_id = profile.id.clone();
        let delete_id = profile.id.clone();
        let is_telnet = profile.kind == SessionKind::Telnet;
        let mut row = div()
            .id(next_click_id())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .mx(px(6.0))
            .my(px(1.0))
            .py(px(3.0))
            .pr(px(6.0))
            .pl(px(6.0 + 18.0 * depth as f32))
            .rounded_sm()
            .cursor_pointer()
            .tooltip(tip(target, theme))
            .hover(move |style| style.bg(rgb(theme.bg_hover)))
            .clickable(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() >= 2 {
                    if open_id.is_empty() {
                        this.open_quick_local_shell(cx);
                    } else {
                        this.open_profile_by_id(&open_id, cx);
                    }
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    if menu_id.is_empty() {
                        this.local_shell_context_menu(x, y, cx);
                    } else {
                        this.profile_context_menu(menu_id.clone(), x, y, cx);
                    }
                }),
            )
            .child(dot(color))
            .child(
                div()
                    .flex_grow(1.0)
                    .min_w(px(0.0))
                    .truncate()
                    .text_color(rgb(theme.fg))
                    .text_size(px(12.0))
                    .child(label),
            );
        if is_telnet {
            row = row.child(
                div()
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(10.0))
                    .child("telnet"),
            );
        }
        if !is_builtin {
            row = row
                .child(
                    small_button("✎", theme)
                        .id(next_click_id())
                        .tooltip(tip(self.tr("Edit").to_string(), theme))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .clickable(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.edit_profile(&edit_id, cx);
                        })),
                )
                .child(
                    small_button("✕", theme)
                        .id(next_click_id())
                        .tooltip(tip(self.tr("Delete").to_string(), theme))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .clickable(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.request_delete_profile(&delete_id, cx);
                        })),
                );
        }
        row.into_any_element()
    }

    pub(crate) fn render_session_panel(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let sections = crate::state::session_panel_sections(
            &self.profiles,
            &self.groups,
            &self.session_filter.value,
            &self.tree_open,
        );
        let filtering = !self.session_filter.value.trim().is_empty();
        let mut list = div().flex().flex_col().pb_2();
        for section in &sections {
            let key = format!("kind:{}", crate::state::kind_key(section.kind));
            let toggle_key = key;
            let menu_kind = section.kind;
            let collapsed = section.collapsed;
            let caret = if collapsed { "▸" } else { "▾" };
            list = list.child(
                div()
                    .id(next_click_id())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .mx(px(6.0))
                    .my(px(1.0))
                    .px(px(6.0))
                    .py(px(4.0))
                    .rounded_sm()
                    .cursor_pointer()
                    .tooltip(tip(
                        self.tr("Right-click to add a group").to_string(),
                        theme,
                    ))
                    .hover(move |style| style.bg(rgb(theme.bg_hover)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.toggle_tree_node(&toggle_key, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.kind_context_menu(
                                menu_kind,
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .w(px(12.0))
                            .text_color(rgb(theme.fg_faint))
                            .text_size(px(10.0))
                            .child(caret),
                    )
                    .child(
                        div()
                            .flex_grow(1.0)
                            .text_color(rgb(theme.fg_dim))
                            .text_size(px(11.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(self.tr(section.label).to_string()),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme.fg_faint))
                            .text_size(px(10.0))
                            .child(section.count.to_string()),
                    ),
            );
            if collapsed {
                continue;
            }
            for row in &section.rows {
                match row {
                    SessionPanelRow::Group {
                        group,
                        depth,
                        count,
                        collapsed,
                    } => {
                        list = list.child(self.render_session_group_row(
                            group, *depth, *count, *collapsed, theme, cx,
                        ));
                    }
                    SessionPanelRow::Profile { profile, depth } => {
                        list =
                            list.child(self.render_session_profile_row(profile, *depth, theme, cx));
                    }
                }
            }
        }
        if filtering && sections.iter().all(|section| section.count == 0) {
            list = list.child(
                div()
                    .p_3()
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(11.0))
                    .child(self.tr_args(
                        "No sessions match “{filter}”.",
                        &[("filter", self.session_filter.value.trim())],
                    )),
            );
        }

        let active = self
            .active_session()
            .map(|session| (session.id.clone(), session.state, session.title()));
        let connected = active
            .as_ref()
            .map(|(_, state, _)| *state == ConnState::Connected)
            .unwrap_or(false);
        let power_color = if connected {
            theme.green
        } else if active.is_some() {
            theme.fg_dim
        } else {
            theme.fg_faint
        };
        let power_tip = match active.as_ref() {
            Some((_, state, tab)) => {
                let title = match state {
                    ConnState::Connected => self.tr("Disconnect"),
                    ConnState::Connecting => self.tr("Connecting…"),
                    ConnState::Closed | ConnState::Error => self.tr("Reconnect"),
                };
                self.tr_args(
                    "{title} · {tab}",
                    &[("title", title), ("tab", tab.as_str())],
                )
            }
            None => self.tr("No active session").to_string(),
        };
        let can_power = active
            .as_ref()
            .is_some_and(|(_, state, _)| *state != ConnState::Connecting);
        let power_id = active.as_ref().map(|(id, state, _)| (id.clone(), *state));
        let mut power = div()
            .id(next_click_id())
            .px(px(5.0))
            .rounded_sm()
            .text_color(rgb(power_color))
            .text_size(px(12.0))
            .tooltip(tip(power_tip, theme))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            );
        if can_power {
            power = power
                .cursor_pointer()
                .hover(move |style| style.bg(rgb(theme.bg_hover)))
                .clickable(cx.listener(move |this, _, _, cx| {
                    if let Some((id, state)) = power_id.as_ref()
                        && *state != ConnState::Connecting
                    {
                        this.toggle_session_connection(id, cx);
                    }
                }));
        }
        let power: AnyElement = power.child("⏻").into_any_element();
        let new_tip = self.tr("New session").to_string();
        let new_button = div()
            .id(next_click_id())
            .px(px(5.0))
            .rounded_sm()
            .text_color(rgb(theme.fg_dim))
            .text_size(px(12.0))
            .cursor_pointer()
            .tooltip(tip(new_tip, theme))
            .hover(move |style| style.bg(rgb(theme.bg_hover)).text_color(rgb(theme.fg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .clickable(cx.listener(|this, _, _, cx| {
                this.request_new_session(cx);
            }))
            .child("＋")
            .into_any_element();

        let filter_focused = self.focus_kind == FocusKind::SessionFilter;
        let filter_value = self.session_filter.value.clone();
        let (filter_before, filter_preedit, filter_after) = self.field_parts(
            &self.session_filter.value,
            self.session_filter.cursor,
            filter_focused,
        );
        let mut filter_input = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(theme.bg_field))
            .border_1()
            .border_color(rgb(if filter_focused {
                theme.accent
            } else {
                theme.border
            }))
            .text_size(px(12.0))
            .text_color(rgb(theme.fg))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.focus_kind = FocusKind::SessionFilter;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(11.0))
                    .child("⌕"),
            );
        if filter_value.is_empty() && filter_preedit.is_empty() {
            filter_input = filter_input.child(
                div()
                    .text_color(rgb(theme.fg_faint))
                    .child(self.tr("Filter sessions").to_string()),
            );
        } else {
            let mut row = div()
                .flex()
                .flex_row()
                .items_center()
                .flex_grow(1.0)
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap();
            if !filter_before.is_empty() {
                row = row.child(filter_before);
            }
            if !filter_preedit.is_empty() {
                row = row.child(
                    div()
                        .text_color(rgb(theme.accent))
                        .underline()
                        .child(filter_preedit),
                );
            }
            if filter_focused {
                row = row.child(
                    div()
                        .w(px(1.0))
                        .h(px(14.0))
                        .bg(rgb(theme.accent))
                        .child(self.ime_caret_probe()),
                );
            }
            if !filter_after.is_empty() {
                row = row.child(filter_after);
            }
            filter_input = filter_input.child(row);
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.surface(theme.bg_panel, self.background_image_path.is_some()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(36.0))
                    .px(px(10.0))
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.begin_panel_drag(
                                PanelName::Sessions,
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                                cx,
                            );
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.panel_header_context_menu(
                                PanelName::Sessions,
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .flex_grow(1.0)
                            .text_color(rgb(theme.fg_dim))
                            .text_size(px(11.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(div().text_color(rgb(theme.panel_session)).child("▤"))
                            .child(self.tr("Session").to_string()),
                    )
                    .child(new_button)
                    .child(power),
            )
            .child(
                div()
                    .px(px(10.0))
                    .pt(px(2.0))
                    .pb(px(6.0))
                    .child(filter_input),
            )
            .child(
                div()
                    .id("session-scroll")
                    .flex_grow(1.0)
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .child(list),
            )
    }

    fn render_toast(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = self.toast.as_ref()?;
        Some(
            div()
                .id(next_click_id())
                .absolute()
                .right(px(18.0))
                .bottom(px(12.0))
                .max_w(px(460.0))
                .px_3()
                .py_2()
                .rounded_md()
                .bg(rgb(theme.menu_bg))
                .border_1()
                .border_color(rgb(theme.accent))
                .shadow_lg()
                .text_color(rgb(theme.fg))
                .text_size(px(12.0))
                .cursor_pointer()
                .tooltip(tip(self.tr("Click to dismiss").to_string(), theme))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.toast = None;
                        this.toast_until = None;
                        cx.notify();
                    }),
                )
                .child(self.error_text(toast))
                .into_any_element(),
        )
    }

    fn render_background_image(&self, path: String) -> AnyElement {
        if self.settings.background_fit == "repeat" {
            return self.render_tiled_background(path);
        }
        let fit = match self.settings.background_fit.as_str() {
            "contain" => gpui::ObjectFit::Contain,
            _ => gpui::ObjectFit::Cover,
        };
        // A PathBuf selects the file resource; a plain String is treated as an
        // embedded asset name and fails to load.
        gpui::img(std::path::PathBuf::from(path))
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .object_fit(fit)
            .into_any_element()
    }

    fn render_tiled_background(&self, path: String) -> AnyElement {
        let source = std::path::PathBuf::from(path);
        gpui::canvas(
            move |_, window, cx| {
                let resource: gpui::Resource = source.into();
                window.use_asset::<gpui::ImgResourceLoader>(&resource, cx)
            },
            |bounds, image, window, _cx| {
                let Some(Ok(image)) = image else {
                    return;
                };
                if image.frame_count() == 0 {
                    return;
                }
                let scale = window.scale_factor().max(0.1);
                let size = image.size(0);
                let tile_w = size.width.0 as f32 / scale;
                let tile_h = size.height.0 as f32 / scale;
                if tile_w < 1.0 || tile_h < 1.0 {
                    return;
                }
                let cols = (f32::from(bounds.size.width) / tile_w).ceil().max(1.0) as usize;
                let rows = (f32::from(bounds.size.height) / tile_h).ceil().max(1.0) as usize;
                let corners = gpui::Corners::all(px(0.0));
                let max_tiles = 4096usize;
                let mut painted = 0usize;
                for row in 0..rows {
                    if painted >= max_tiles {
                        break;
                    }
                    let y = f32::from(bounds.origin.y) + row as f32 * tile_h;
                    for col in 0..cols {
                        if painted >= max_tiles {
                            break;
                        }
                        let x = f32::from(bounds.origin.x) + col as f32 * tile_w;
                        let tile = gpui::Bounds {
                            origin: gpui::point(px(x), px(y)),
                            size: gpui::size(px(tile_w), px(tile_h)),
                        };
                        let _ = window.paint_image(bounds, tile, corners, image.clone(), 0, false);
                        painted += 1;
                    }
                }
            },
        )
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .size_full()
        .into_any_element()
    }

    fn render_workspace_frame(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let center = self.render_workspace(theme, window, cx);
        div()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .child(center)
            .into_any_element()
    }

    fn render_dock_with_size(
        &self,
        dock: DockSlot,
        panels: &[PanelName],
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let width = self.dock_side_width(dock);
        let height = self.bottom_dock_height();
        let inner = self.render_dock_area(dock, panels, theme, cx);
        match dock {
            DockSlot::Left | DockSlot::Right => div()
                .w(px(width))
                .h_full()
                .flex_shrink_0()
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .child(inner),
            DockSlot::Bottom => div()
                .h(px(height))
                .w_full()
                .flex_shrink_0()
                .min_w(px(0.0))
                .flex()
                .flex_row()
                .child(inner),
        }
    }

    fn render_app_body(&self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let left = self.dock_panels(DockSlot::Left);
        let right = self.dock_panels(DockSlot::Right);
        let bottom = self.dock_panels(DockSlot::Bottom);

        let mut main = div()
            .relative()
            .flex()
            .flex_row()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0));
        if !left.is_empty() {
            main = main.child(self.render_dock_with_size(DockSlot::Left, &left, theme, cx));
        }
        main = main.child(self.render_workspace_frame(theme, window, cx));
        if !right.is_empty() {
            main = main.child(self.render_dock_with_size(DockSlot::Right, &right, theme, cx));
        }
        if !left.is_empty() {
            let width = self.dock_side_width(DockSlot::Left);
            main = main.child(self.render_dock_splitter(DockSlot::Left, width, theme, cx));
        }
        if !right.is_empty() {
            let width = self.dock_side_width(DockSlot::Right);
            main = main.child(self.render_dock_splitter(DockSlot::Right, width, theme, cx));
        }

        let mut body = div()
            .relative()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .min_h(px(0.0))
            .child(main);
        if !bottom.is_empty() {
            body = body.child(self.render_dock_with_size(DockSlot::Bottom, &bottom, theme, cx));
            let height = self.bottom_dock_height();
            body = body.child(self.render_dock_splitter(DockSlot::Bottom, height, theme, cx));
        }
        body
    }

    fn render_context_menu_panel(
        &self,
        items: &[ContextItem],
        theme: Theme,
        in_submenu: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut panel = div()
            .min_w(px(200.0))
            .max_h(px((self.window_size.1 - 16.0).max(120.0)))
            .overflow_hidden()
            .py_1()
            .rounded_sm()
            .bg(rgb(theme.menu_bg))
            .border_1()
            .border_color(rgb(theme.menu_border))
            .shadow_lg()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            );
        let show_check = items
            .iter()
            .any(|item| !item.heading && !item.separator && item.checked.is_some());
        let show_icons = items
            .iter()
            .any(|item| !item.heading && !item.separator && item.icon.is_some());
        for (index, item) in items.iter().enumerate() {
            if item.separator {
                panel = panel.child(div().h(px(1.0)).my_1().mx_2().bg(rgb(theme.border)));
                continue;
            }
            if item.heading {
                panel = panel.child(
                    div()
                        .px_2()
                        .pt_1()
                        .pb(px(2.0))
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(theme.fg_faint))
                        .child(self.tr(&item.label).to_string()),
                );
                continue;
            }
            let disabled = item.disabled;
            // Destructive entries read in red like the baseline's `danger: true` items.
            let danger = !disabled
                && (item.danger
                    || matches!(
                        &item.action,
                        crate::state::ContextAction::SenderDelete(_)
                            | crate::state::ContextAction::ProfileDelete(_)
                            | crate::state::ContextAction::GroupDelete(_)
                            | crate::state::ContextAction::FileDelete(_)
                    ));
            let fg = if disabled {
                theme.fg_faint
            } else if danger {
                theme.red
            } else {
                theme.fg
            };
            let indent = 8.0 + item.indent as f32 * 14.0;
            let mut row = div()
                .id(next_click_id())
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .pl(px(indent))
                .pr_2()
                .py_1()
                .text_size(px(12.0))
                .text_color(rgb(fg));
            if show_check {
                let mark = match (&item.mark, item.checked) {
                    (Some(ContextMark::Radio), Some(true)) => "●",
                    (_, Some(true)) => "✓",
                    _ => "",
                };
                row = row.child(div().w(px(14.0)).text_color(rgb(theme.accent)).child(mark));
            }
            if show_icons {
                let icon_color = if disabled { theme.fg_faint } else { fg };
                let icon = match item.icon {
                    Some(path) => div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(14.0))
                        .child(
                            gpui::svg()
                                .path(path)
                                .size(px(13.0))
                                .text_color(rgb(icon_color)),
                        ),
                    None => div().size(px(14.0)),
                };
                row = row.child(icon);
            }
            if let Some(swatch) = item.swatch {
                let dot = match swatch {
                    Some(color) => div().size(px(10.0)).rounded_full().bg(rgb(color)),
                    None => div()
                        .size(px(10.0))
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(theme.fg_faint)),
                };
                row = row.child(dot);
            }
            row = row.child(div().flex_grow(1.0).child(self.tr(&item.label).to_string()));
            if let Some(shortcut) = &item.shortcut {
                row = row.child(
                    div()
                        .text_color(rgb(theme.fg_faint))
                        .text_size(px(11.0))
                        .child(shortcut.clone()),
                );
            }
            if !item.children.is_empty() {
                let open = self.context_submenu == Some(index);
                let submenu_offset = context_submenu_offset(items, index);
                row = row
                    .child(
                        div()
                            .text_color(rgb(theme.fg_faint))
                            .text_size(px(11.0))
                            .child("▸"),
                    )
                    .when(!disabled, |d| d.cursor_pointer())
                    .when(open, |d| d.bg(rgb(theme.bg_active)))
                    .when(!disabled, |d| {
                        d.hover(move |style| style.bg(rgb(theme.bg_hover)))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && !in_submenu && this.context_submenu != Some(index) {
                            this.context_submenu = Some(index);
                            this.context_submenu_y = submenu_offset;
                            cx.notify();
                        }
                    }))
                    .clickable(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.context_submenu = Some(index);
                        this.context_submenu_y = submenu_offset;
                        cx.notify();
                    }));
                panel = panel.child(row);
                continue;
            }
            if disabled {
                panel = panel.child(row);
                continue;
            }
            let action = item.action.clone();
            row = row
                .cursor_pointer()
                .hover(move |style| style.bg(rgb(theme.bg_hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                )
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered && !in_submenu && this.context_submenu.is_some() {
                        this.context_submenu = None;
                        cx.notify();
                    }
                }))
                .clickable(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.perform_context_action(action.clone(), cx);
                }));
            panel = panel.child(row);
        }
        panel
    }

    fn render_context_menu(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        // Estimate from the actual rows instead of a fixed 60/140px: menus can
        // have ten-plus entries and must stay inside the window.
        const CONTEXT_MENU_WIDTH: f32 = 202.0;
        const CONTEXT_SUBMENU_WIDTH: f32 = 202.0;
        let menu_height = context_menu_height(&menu.items);
        let raw_left = if menu.align_right {
            menu.x - CONTEXT_MENU_WIDTH
        } else {
            menu.x
        };
        let menu_left = raw_left
            .min((self.window_size.0 - CONTEXT_MENU_WIDTH).max(4.0))
            .max(4.0);
        let menu_top = menu
            .y
            .min((self.window_size.1 - menu_height).max(4.0))
            .max(4.0);
        let panel = self.render_context_menu_panel(&menu.items, theme, false, cx);
        let mut wrapper = div()
            .id(next_click_id())
            .absolute()
            .left(px(menu_left))
            .top(px(menu_top))
            .child(panel);
        let submenu_index = self.context_submenu.filter(|index| {
            menu.items
                .get(*index)
                .is_some_and(|item| !item.children.is_empty())
        });
        if let Some(index) = submenu_index
            && let Some(item) = menu.items.get(index)
        {
            let submenu = self.render_context_menu_panel(&item.children, theme, true, cx);
            let submenu_height = context_menu_height(&item.children);
            let offset = context_submenu_offset(&menu.items, index);
            let max_top = (self.window_size.1 - menu_top - submenu_height).max(0.0);
            let top = offset.min(max_top).max(0.0);
            let open_left = menu_left + CONTEXT_MENU_WIDTH + CONTEXT_SUBMENU_WIDTH
                > self.window_size.0
                && menu_left - CONTEXT_SUBMENU_WIDTH >= 4.0;
            let left = if open_left {
                -CONTEXT_SUBMENU_WIDTH
            } else {
                CONTEXT_MENU_WIDTH
            };
            wrapper = wrapper.child(submenu.absolute().left(px(left)).top(px(top)));
        }
        Some(wrapper.into_any_element())
    }
}

fn context_menu_row_height(item: &ContextItem) -> f32 {
    if item.separator {
        9.0
    } else if item.heading {
        22.0
    } else {
        24.0
    }
}

fn context_menu_height(items: &[ContextItem]) -> f32 {
    // Panel top padding (4px) plus each row: rows are py_1 + a 12px text line,
    // separators are a 1px rule with my_1.
    8.0 + items.iter().map(context_menu_row_height).sum::<f32>()
}

/// Approximate width of a menu bar dropdown panel, used to keep submenus on
/// screen (the panel itself is at least 230px plus borders).
const MENU_PANEL_W: f32 = 232.0;
const MENU_SUBMENU_W: f32 = 232.0;

fn menu_entries_height(entries: &[MenuEntry]) -> f32 {
    8.0 + entries
        .iter()
        .map(|item| if item.separator { 9.0 } else { 24.0 })
        .sum::<f32>()
}

fn menu_submenu_offset(entries: &[MenuEntry], index: usize) -> f32 {
    4.0 + entries[..index]
        .iter()
        .map(|item| if item.separator { 9.0 } else { 24.0 })
        .sum::<f32>()
}

fn context_submenu_offset(items: &[ContextItem], index: usize) -> f32 {
    4.0 + items[..index]
        .iter()
        .map(context_menu_row_height)
        .sum::<f32>()
}

impl EdgeTermApp {
    fn render_crash_screen(
        &mut self,
        report: String,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let report_copy = report.clone();
        let path = crate::crash_report::report_path();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .bg(rgb(theme.bg_app))
            .text_color(rgb(theme.fg))
            .child(
                div()
                    .text_size(px(20.0))
                    .text_color(rgb(theme.red))
                    .child(self.tr("EdgeTerm crashed")),
            )
            .child(
                div()
                    .max_w(px(640.0))
                    .text_size(px(12.0))
                    .text_center()
                    .text_color(rgb(theme.fg_dim))
                    .child(self.tr(
                        "The interface stopped rendering. Open sessions keep running; try again, or copy the details before quitting.",
                    )),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.fg_dim))
                    .child(format!(
                        "{}: {}",
                        self.tr("Crash report saved to"),
                        path.display()
                    )),
            )
            .child(
                div()
                    .max_w(px(760.0))
                    .max_h(px(360.0))
                    .overflow_hidden()
                    .p_3()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.bg_panel))
                    .font(self.terminal_font())
                    .text_size(px(11.0))
                    .child(report),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        ui_button(self.tr("Close"), theme)
                            .clickable(cx.listener(|_, _, _, cx| cx.quit())),
                    )
                    .child(
                        accent_button(self.tr("Retry"), theme).clickable(cx.listener(
                            |this, _, _, cx| {
                                crate::crash_report::clear_pending_crash();
                                this.crash_copied = None;
                                this.focus_kind = FocusKind::Terminal;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        ui_button(self.tr("Copy Report"), theme).clickable(cx.listener(
                            move |this, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    report_copy.clone(),
                                ));
                                this.crash_copied = Some(true);
                                cx.notify();
                            },
                        )),
                    )
                    .when(self.crash_copied.is_some(), |row| {
                        row.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(rgb(if self.crash_copied == Some(true) {
                                    theme.green
                                } else {
                                    theme.red
                                }))
                                .child(if self.crash_copied == Some(true) {
                                    self.tr("Copied")
                                } else {
                                    self.tr("Copy failed")
                                }),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for EdgeTermApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        reset_click_ids();
        let theme = self.theme();
        if let Some(report) = crate::crash_report::pending_crash() {
            return self.render_crash_screen(report, theme, cx);
        }
        if self.dialog.is_none() {
            self.dialog_offset = (0.0, 0.0);
            self.dialog_drag = None;
            self.dialog_attention = false;
        }
        self.update_window_size(window, cx);
        self.refresh_terminal_cell_width(cx);

        let mut root = div()
            .id("edgeterm-root")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.bg_app))
            .text_color(rgb(theme.fg))
            .text_size(px(self.settings.panel_font_size))
            .font_family(self.panel_font_family())
            .track_focus(&self.focus)
            .child({
                let input_view = cx.entity();
                let input_focus = self.focus.clone();
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        window.handle_input(
                            &input_focus,
                            ElementInputHandler::new(bounds, input_view.clone()),
                            cx,
                        );
                    },
                )
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full()
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.on_key_down(event, cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.drag.is_some() {
                    this.drag_mouse_move(
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                }
                if this.tab_drag.is_some() {
                    this.tab_drag_mouse_move(
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                }
                if let Some(id) = this.selecting.clone() {
                    this.terminal_mouse_move(
                        &id,
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                }
                if this.dialog_drag.is_some() {
                    this.dialog_drag_move(
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                }
                if this.display_slider_drag.is_some() {
                    this.drag_display_slider(f32::from(event.position.x));
                    cx.notify();
                }
                if this.tmux_selecting.is_some() {
                    this.tmux_pane_mouse_move(
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                }
                if this.tmux_resize_drag.is_some() {
                    this.drag_tmux_resize(
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                }
                if this.terminal_scrollbar_drag.is_some() {
                    this.drag_terminal_scrollbar(f32::from(event.position.y), cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.drag.is_some() {
                        this.drag_mouse_up(cx);
                    }
                    if this.tab_drag.is_some() {
                        this.tab_drag_mouse_up(cx);
                    }
                    if let Some(id) = this.selecting.clone() {
                        this.terminal_mouse_up(&id, cx);
                    }
                    if this.dialog_drag.is_some() {
                        this.end_dialog_drag();
                    }
                    if this.display_slider_drag.is_some() {
                        this.end_display_slider();
                    }
                    if this.tmux_selecting.is_some() {
                        this.tmux_pane_mouse_up(cx);
                    }
                    if this.tmux_resize_drag.is_some() {
                        this.end_tmux_resize(cx);
                    }
                    if this.terminal_scrollbar_drag.is_some() {
                        this.end_terminal_scrollbar();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _, _, cx| {
                    if let Some(id) = this.active_session_id() {
                        this.terminal_mouse_up(&id, cx);
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    if let Some(id) = this.active_session_id() {
                        this.terminal_mouse_up(&id, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    let mut changed = false;
                    if this.context_menu.is_some() || this.open_menu.is_some() {
                        this.context_menu = None;
                        this.context_submenu = None;
                        this.open_menu = None;
                        this.open_submenu = None;
                        changed = true;
                    }
                    if this.sender.more_open {
                        this.sender.more_open = false;
                        this.sender.search.clear();
                        this.sender.page = 0;
                        if this.focus_kind == FocusKind::SenderSearch {
                            this.focus_kind = FocusKind::Terminal;
                        }
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                }),
            );

        // Paint the backdrop first so the menu bar and every panel sit above it.
        if let Some(path) = self.background_image_path.clone() {
            root = root.child(self.render_background_image(path));
        }
        root = root.child(self.render_menu_bar(theme, cx));

        root = root.child(self.render_app_body(theme, window, cx));

        if let Some(id) = self.open_menu {
            let entries = self.menu_entries(id);
            let max_left = (self.window_size.0 - MENU_PANEL_W - 4.0).max(4.0);
            let menu_left = self
                .menu_anchors
                .lock()
                .get(&id)
                .map(|bounds| f32::from(bounds.left()))
                .unwrap_or(8.0)
                .min(max_left)
                .max(4.0);
            root = root.child(
                self.render_menu_panel(&entries, theme, false, cx)
                    .absolute()
                    .top(px(MENU_H))
                    .left(px(menu_left)),
            );
            if let Some(index) = self.open_submenu
                && let Some(item) = entries.get(index).filter(|item| !item.children.is_empty())
            {
                let submenu_height = menu_entries_height(&item.children);
                let offset = menu_submenu_offset(&entries, index);
                let max_top = (self.window_size.1 - submenu_height - 4.0).max(MENU_H);
                let top = (MENU_H + offset).min(max_top);
                let right_left = menu_left + MENU_PANEL_W;
                let flipped_left = menu_left - MENU_SUBMENU_W;
                let left = if right_left + MENU_SUBMENU_W > self.window_size.0 - 4.0
                    && flipped_left >= 4.0
                {
                    flipped_left
                } else {
                    right_left.min((self.window_size.0 - MENU_SUBMENU_W - 4.0).max(4.0))
                };
                root = root.child(
                    self.render_menu_panel(&item.children, theme, true, cx)
                        .absolute()
                        .top(px(top))
                        .left(px(left)),
                );
            }
        }
        if let Some(ghost) = self.render_tab_drag_ghost(theme) {
            root = root.child(ghost);
        }
        if let Some(toast) = self.render_toast(theme, cx) {
            root = root.child(toast);
        }
        if let Some(menu) = self.render_context_menu(theme, cx) {
            root = root.child(menu);
        }
        if self.sender.more_open {
            root = root.child(self.render_sender_more_popup(theme, cx));
        }
        if let Some(overlay) = self.render_panel_drop_overlay(self.lang(), theme) {
            root = root.child(overlay);
        }
        if self.find.open {
            root = root.child(self.render_find_overlay(theme, cx));
        }
        if self.dialog.is_some() {
            root = root.child(self.render_dialog(theme, cx));
        }
        if self.clipboard_prompt.is_some() {
            root = root.child(self.render_clipboard_prompt(theme, cx));
        }
        root.into_any_element()
    }
}
