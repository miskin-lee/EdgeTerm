//! Modal dialogs: session editor, host key, authentication, confirmations,
//! paste warning and generic input dialogs.

use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, MouseButton, MouseDownEvent, div, px, rgb, rgba};

use edgeterm_core::model::SessionKind;

use crate::state::{
    Dialog, EdgeTermApp, FocusKind, SESSION_COLORS, SessionDialogState, group_category,
};
use crate::theme::Theme;
use crate::ui::{ClickExt, accent_button, muted, ui_button};

/// Splits text into the lines a prompt previews: one trailing newline is
/// dropped and CRLF / CR / LF all separate lines.
fn preview_lines(text: &str) -> Vec<String> {
    let body = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .or_else(|| text.strip_suffix('\r'))
        .unwrap_or(text);
    if body.is_empty() {
        return Vec::new();
    }
    let bytes = body.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' || bytes[i] == b'\n' {
            lines.push(body[start..i].to_string());
            if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i += 2;
            } else {
                i += 1;
            }
            start = i;
        } else {
            i += 1;
        }
    }
    lines.push(body[start..].to_string());
    lines
}

pub(crate) fn modal_button(label: impl Into<gpui::SharedString>, theme: Theme) -> Div {
    div()
        .h(px(30.0))
        .px_3()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .bg(rgb(theme.bg_field))
        .border_1()
        .border_color(rgb(theme.border))
        .text_size(px(12.0))
        .text_color(rgb(theme.fg))
        .cursor_pointer()
        .hover(move |s| {
            s.bg(rgb(theme.bg_hover))
                .border_color(rgb(theme.border_strong))
        })
        .child(label.into())
}

pub(crate) fn modal_primary_button(label: impl Into<gpui::SharedString>, theme: Theme) -> Div {
    modal_button(label, theme)
        .bg(rgb(theme.accent))
        .border_color(rgb(theme.accent))
        .text_color(rgb(theme.accent_contrast))
        .hover(move |s| s.border_color(rgb(theme.fg)))
}

fn two_col(left: AnyElement, right: AnyElement) -> Div {
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap_3()
        .w_full()
        .child(div().flex_1().min_w(px(0.0)).child(left))
        .child(div().flex_1().min_w(px(0.0)).child(right))
}

fn danger_button(label: impl Into<gpui::SharedString>, theme: Theme) -> Div {
    div()
        .px_3()
        .py_1()
        .rounded_sm()
        .bg(rgb(theme.red))
        .text_color(rgb(0xffffff))
        .text_size(px(12.0))
        .cursor_pointer()
        .child(label.into())
}

impl EdgeTermApp {
    pub fn render_dialog(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let dismiss_on_backdrop = matches!(
            self.dialog,
            Some(
                Dialog::HostKey { .. }
                    | Dialog::PasteWarning { .. }
                    | Dialog::ConfirmClose { .. }
                    | Dialog::ConfirmQuit
                    | Dialog::ConfirmDeleteProfile { .. }
                    | Dialog::ConfirmDeleteGroup { .. }
                    | Dialog::ConfirmDeleteFiles { .. }
                    | Dialog::ConfirmReplaceBatch { .. }
                    | Dialog::ConfirmClearHistory
                    | Dialog::ConfirmResetSettings
                    | Dialog::ConfirmImportSettings { .. }
                    | Dialog::Message { .. }
                    | Dialog::About
                    | Dialog::Update
            )
        );
        let Some(dialog) = self.dialog.as_ref() else {
            return div().into_any_element();
        };
        let panel = match dialog {
            Dialog::Session(state) => self.render_session_dialog(state, theme, cx),
            Dialog::HostKey {
                change, session_id, ..
            } => self.render_host_key_dialog(change, session_id, theme, cx),
            Dialog::Auth { prompt } => self.render_auth_dialog(prompt, theme, cx),
            Dialog::ConfirmClose { session_ids } => {
                self.render_close_confirm(session_ids, theme, cx)
            }
            Dialog::ConfirmQuit => {
                let live: Vec<(String, String)> = self
                    .sessions
                    .values()
                    .filter(|session| {
                        matches!(
                            session.state,
                            crate::state::ConnState::Connected
                                | crate::state::ConnState::Connecting
                        )
                    })
                    .map(|session| {
                        (
                            session.title(),
                            session.profile.protocol().to_uppercase(),
                        )
                    })
                    .collect();
                let total = live.len();
                let mut lines = vec![
                    self.tr_args("Quit with {count} active sessions?", &[("count", &total.to_string())]),
                ];
                for (title, protocol) in live.iter().take(4) {
                    lines.push(format!("  {title} · {protocol}"));
                }
                if total > 4 {
                    lines.push(format!(
                        "  {}",
                        self.tr_args("… and {count} more", &[("count", &(total - 4).to_string())])
                    ));
                }
                lines.push(String::new());
                lines.push(self.tr("All connections will be disconnected and their terminal output discarded.").to_string());
                let body = lines.join("\n");
                self.render_confirm_danger(
                    "Quit EdgeTerm",
                    &body,
                    "Quit",
                    true,
                    theme,
                    cx,
                    |this, _, cx| this.quit_now(cx),
                )
            }
            Dialog::ConfirmDeleteProfile {
                id,
                name,
                kind,
                target,
                scoped_commands,
            } => {
                let id = id.clone();
                let name = name.clone();
                let kind = *kind;
                let target = target.clone();
                let scoped_commands = *scoped_commands;
                self.render_delete_profile_dialog(
                    &id,
                    &name,
                    kind,
                    &target,
                    scoped_commands,
                    theme,
                    cx,
                )
            }
            Dialog::ConfirmDeleteGroup {
                id,
                name,
                sessions,
                scoped_commands,
            } => {
                let id = id.clone();
                let name = name.clone();
                let sessions = *sessions;
                let scoped_commands = *scoped_commands;
                self.render_delete_group_dialog(&id, &name, sessions, scoped_commands, theme, cx)
            }
            Dialog::GroupName { .. } => self.render_group_name_dialog(theme, cx),
            Dialog::ConfirmDeleteFiles { side, entries } => {
                let entries = entries.clone();
                let side = side.clone();
                let location = self.side_title(&side);
                let (title, hint) = if entries.len() == 1 {
                    let entry = &entries[0];
                    if entry.is_dir {
                        (
                            "Delete Folder".to_string(),
                            self.tr(
                                "The folder and everything in it will be deleted. This cannot be undone.",
                            )
                            .to_string(),
                        )
                    } else if entry.is_symlink {
                        (
                            "Delete Link".to_string(),
                            self.tr("Only the link is deleted, not what it points at.").to_string(),
                        )
                    } else {
                        (
                            "Delete File".to_string(),
                            self.tr("This cannot be undone.").to_string(),
                        )
                    }
                } else {
                    (
                        self.tr_args(
                            "Delete {count} Items",
                            &[("count", &entries.len().to_string())],
                        ),
                        self.tr(
                            "The items and the contents of any folders will be deleted. This cannot be undone.",
                        )
                        .to_string(),
                    )
                };
                let mut lines = Vec::new();
                if entries.len() == 1 {
                    lines.push(format!("{} · {}", location, entries[0].path));
                } else {
                    for entry in entries.iter().take(5) {
                        lines.push(format!("  {}", entry.name));
                    }
                    if entries.len() > 5 {
                        lines.push(format!(
                            "  {}",
                            self.tr_args(
                                "… and {count} more",
                                &[("count", &(entries.len() - 5).to_string())]
                            )
                        ));
                    }
                }
                lines.push(String::new());
                lines.push(hint);
                let body = lines.join("\n");
                self.render_confirm_danger(
                    &title,
                    &body,
                    "Delete",
                    true,
                    theme,
                    cx,
                    move |this, _, cx| {
                        this.dialog = None;
                        this.delete_entries_now(side.clone(), entries.clone(), cx);
                    },
                )
            }
            Dialog::ConfirmReplaceBatch {
                local,
                remote,
                items,
                upload,
                message,
                ok_label,
                dest_dir,
            } => {
                let local = local.clone();
                let remote = remote.clone();
                let items = items.clone();
                let upload = *upload;
                let message = message.clone();
                let ok_label = ok_label.clone();
                let dest_dir = dest_dir.clone();
                self.render_confirm(
                    "Replace existing files?",
                    &message,
                    &ok_label,
                    theme,
                    cx,
                    move |this, _, cx| {
                        this.dialog = None;
                        this.perform_batch_confirm(
                            local.clone(),
                            remote.clone(),
                            items.clone(),
                            upload,
                            dest_dir.clone(),
                            cx,
                        );
                    },
                )
            }
            Dialog::PasteWarning { session_id, text } => {
                let id = session_id.clone();
                let text = text.clone();
                self.render_paste_warning(&id, &text, theme, cx)
            }
            Dialog::Input(_) => self.render_input_dialog(theme, cx),
            Dialog::Message { title, body } => self.render_message_dialog(title, body, theme, cx),
            Dialog::About => self.render_about_dialog(theme, cx),
            Dialog::Settings => self.render_settings_dialog(theme, cx),
            Dialog::Display => self.render_display_settings_dialog(theme, cx),
            Dialog::Update => self.render_update_dialog(theme, cx),
            Dialog::Shortcuts { .. } => self.render_shortcuts_dialog(theme, cx),
            Dialog::ImportSessions { data, path } => {
                let body = format!(
                    "{}\n\n{}\n{}\n{}",
                    self.tr_args("Import from {path}?", &[("path", path.as_str())]),
                    self.tr_args(
                        "{count} session(s)",
                        &[("count", &data.profiles.len().to_string())],
                    ),
                    self.tr_args(
                        "{count} group(s)",
                        &[("count", &data.groups.len().to_string())],
                    ),
                    self.tr_args(
                        "{count} sender command(s)",
                        &[("count", &data.sender_commands.len().to_string())],
                    ),
                );
                let data = data.clone();
                self.render_confirm(
                    "Import Sessions",
                    &body,
                    "Import",
                    theme,
                    cx,
                    move |this, _, cx| {
                        this.dialog = None;
                        match this.service.import_app_data(data.clone()) {
                            Ok(summary) => {
                                this.refresh_profiles();
                                this.refresh_sender_commands();
                                let summary_text = this.tr_args(
                                    "{profiles} session(s), {groups} group(s) and {commands} sender command(s) imported.",
                                    &[
                                        ("profiles", &summary.profiles.to_string()),
                                        ("groups", &summary.groups.to_string()),
                                        ("commands", &summary.sender_commands.to_string()),
                                    ],
                                );
                                this.open_message("Sessions imported", summary_text, cx);
                            }
                            Err(error) => this.toast(this.tr_args("Import failed: {error}", &[("error", &error.to_string())])),
                        }
                        cx.notify();
                    },
                )
            }
            Dialog::SshConfig { preview, selected } => {
                self.render_ssh_config_dialog(preview, selected, theme, cx)
            }
            Dialog::ConfirmClearHistory => self.render_confirm(
                "Clear Command History",
                "Forget every command remembered for suggestions?",
                "Clear",
                theme,
                cx,
                |this, _, cx| {
                    let _ = this.service.clear_command_history();
                    this.command_history.clear();
                    for session in this.sessions.values_mut() {
                        session.suggestions.clear();
                        session.suggestion_index = -1;
                    }
                    this.dialog = None;
                    this.toast("Command history cleared");
                    cx.notify();
                },
            ),
            Dialog::ConfirmImportSettings { .. } => self.render_confirm(
                "Import Settings",
                "Replace the current settings with the ones in the file? Saved sessions are not affected.",
                "Import",
                theme,
                cx,
                |this, _, cx| {
                    if let Some(Dialog::ConfirmImportSettings { value }) = this.dialog.clone() {
                        let old_image = this.settings.background_image.clone();
                        this.settings.import_value(&value);
                        let _ = this.settings.save();
                        this.apply_settings_live_change(old_image, cx);
                        this.toast("Settings imported");
                    }
                    this.dialog = None;
                    cx.notify();
                },
            ),
            Dialog::ConfirmResetSettings => self.render_confirm(
                "Restore Defaults",
                "Reset every setting, including shortcuts, to its default?",
                "Restore",
                theme,
                cx,
                |this, _, cx| {
                    let old_image = this.settings.background_image.clone();
                    this.settings = crate::settings::Settings::default();
                    let _ = this.settings.save();
                    this.dialog = None;
                    this.apply_settings_live_change(old_image, cx);
                    this.toast("Settings restored to defaults");
                    cx.notify();
                },
            ),
        };
        div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000088))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if dismiss_on_backdrop {
                        this.cancel_dialog(cx);
                    } else {
                        this.flash_dialog_attention(cx);
                    }
                }),
            )
            .child(
                div()
                    .relative()
                    .left(px(self.dialog_offset.0))
                    .top(px(self.dialog_offset.1))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(0.0))
                            .left(px(0.0))
                            .right(px(0.0))
                            .h(px(36.0))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.begin_dialog_drag(
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                        cx,
                                    );
                                }),
                            ),
                    )
                    .child(panel),
            )
            .into_any_element()
    }

    /// Asked the first time a session's program sets the clipboard with OSC 52.
    /// Enter allows and Esc denies; the checkbox also makes "allow" the saved
    /// default.
    pub fn render_clipboard_prompt(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(prompt) = self.clipboard_prompt.as_ref() else {
            return div().into_any_element();
        };
        let session = self
            .sessions
            .get(&prompt.session_id)
            .map(|session| session.title())
            .unwrap_or_else(|| self.tr("a session").to_string());
        let text = prompt.text.clone();
        let always = prompt.always;
        let count = text.encode_utf16().count();
        let lines = preview_lines(&text);
        let shown = lines.len().min(6);
        let more = lines.len().saturating_sub(shown);
        let mut preview = div()
            .flex()
            .flex_col()
            .max_h(px(150.0))
            .overflow_hidden()
            .p_2()
            .rounded_sm()
            .bg(rgb(theme.bg_field))
            .text_color(rgb(theme.fg_dim))
            .text_size(px(11.0));
        for line in &lines[..shown] {
            let shown_line: String = if line.chars().count() > 120 {
                let mut truncated: String = line.chars().take(120).collect();
                truncated.push('…');
                truncated
            } else {
                line.clone()
            };
            preview = preview.child(div().child(shown_line));
        }
        if more > 0 {
            preview =
                preview.child(div().text_color(rgb(theme.fg_faint)).child(
                    self.tr_args("… and {count} more lines", &[("count", &more.to_string())]),
                ));
        }
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(12.0))
            .child(
                div()
                    .text_color(rgb(theme.fg))
                    .child(format!(
                        "{} {session} {} {count} {}",
                        self.tr("A program in"),
                        self.tr("wants to copy"),
                        self.tr(
                            "characters to the clipboard. Allowing it lets this session set the clipboard until it closes."
                        ),
                    )),
            )
            .child(preview)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .clickable(cx.listener(|this, _, _, cx| {
                        if let Some(prompt) = this.clipboard_prompt.as_mut() {
                            prompt.always = !prompt.always;
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(15.0))
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(theme.border_strong))
                            .bg(rgb(if always {
                                theme.accent
                            } else {
                                theme.bg_field
                            }))
                            .text_color(rgb(theme.accent_contrast))
                            .text_size(px(11.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if always { "✓" } else { "" }),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme.fg))
                            .text_size(px(11.0))
                            .child(self.tr("Always allow programs to set the clipboard")),
                    ),
            );
        let hint = self.tr_format(
            "Enter {} · Esc {}",
            &[self.tr("allow"), self.tr("deny")],
        );
        let buttons = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_grow(1.0)
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(10.0))
                    .child(hint),
            )
            .child(
                ui_button(self.tr("Deny"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.deny_clipboard_prompt(cx);
                })),
            )
            .child(
                accent_button(self.tr("Allow"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.allow_clipboard_prompt(cx);
                })),
            )
            .into_any_element();
        let panel = self.dialog_panel(
            self.tr("Allow Clipboard Access"),
            520.0,
            theme,
            body.into_any_element(),
            buttons,
        );
        div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000088))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.deny_clipboard_prompt(cx);
                }),
            )
            .child(
                div()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .child(panel),
            )
            .into_any_element()
    }

    pub(crate) fn dialog_panel(
        &self,
        title: &str,
        width: f32,
        theme: Theme,
        body: AnyElement,
        buttons: AnyElement,
    ) -> AnyElement {
        self.dialog_panel_with_subtitle(title, None, width, theme, body, buttons)
    }

    pub(crate) fn dialog_panel_with_subtitle(
        &self,
        title: &str,
        subtitle: Option<String>,
        width: f32,
        theme: Theme,
        body: AnyElement,
        buttons: AnyElement,
    ) -> AnyElement {
        let mut heading = div()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .gap(px(1.0))
            .child(
                div()
                    .text_color(rgb(theme.fg))
                    .text_size(px(14.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.tr(title).to_string()),
            );
        if let Some(subtitle) = subtitle {
            heading = heading.child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .truncate()
                    .child(subtitle),
            );
        }
        div()
            .w(px(width))
            .max_h(px((self.window_size.1 - 80.0).max(240.0)))
            .flex()
            .flex_col()
            .rounded_md()
            .bg(rgb(theme.menu_bg))
            .border_1()
            .border_color(rgb(if self.dialog_attention {
                theme.red
            } else {
                theme.menu_border
            }))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .child(heading),
            )
            .child(
                div()
                    .id("dialog-body")
                    .flex_grow(1.0)
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .px_3()
                    .py_2()
                    .child(body),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(theme.border))
                    .child(buttons),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn modal_card_panel(
        &self,
        title: &str,
        subtitle: Option<String>,
        width: f32,
        theme: Theme,
        body: AnyElement,
        buttons: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let handle = self.active_dialog_scroll();
        let max_y = f32::from(handle.max_offset().y).max(0.0);
        let viewport_h = f32::from(handle.bounds().size.height).max(100.0);
        // The column also holds two 18px arrows, two 4px gaps and 16px of
        // vertical padding; budgeting only part of that made the rail taller
        // than the viewport and stretched the card on every re-render.
        let track_h = (viewport_h - 60.0).max(20.0);
        let ratio = if max_y > 0.0 {
            (viewport_h / (viewport_h + max_y)).clamp(0.05, 1.0)
        } else {
            1.0
        };
        let min_thumb = 20.0_f32.min(track_h);
        let thumb_h = (track_h * ratio).min(track_h).max(min_thumb);
        let scrolled = (-f32::from(handle.offset().y)).clamp(0.0, max_y);
        let thumb_top = if max_y > 0.0 {
            (scrolled / max_y) * (track_h - thumb_h)
        } else {
            0.0
        };

        let mut heading = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .gap_1()
            .child(
                div()
                    .text_color(rgb(theme.fg))
                    .text_size(px(14.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.tr(title).to_string()),
            );
        if let Some(subtitle) = subtitle {
            heading = heading.child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .truncate()
                    .child(subtitle),
            );
        }
        let mut footer_row = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .gap_2()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(rgb(theme.border));
        for button in buttons {
            footer_row = footer_row.child(button);
        }
        let scrollbar = div()
            .w(px(18.0))
            .flex_shrink_0()
            .py_2()
            .pr_1()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .child(
                div()
                    .w_full()
                    .h(px(18.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .text_size(px(9.0))
                    .text_color(rgb(theme.fg_dim))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(theme.bg_hover)).text_color(rgb(theme.fg)))
                    .clickable(cx.listener(|this, _, _, cx| {
                        this.scroll_active_dialog_by(-90.0, cx);
                    }))
                    .child("▲"),
            )
            .child(
                div()
                    .relative()
                    .w(px(5.0))
                    .h(px(track_h))
                    .rounded_full()
                    .bg(rgb(theme.bg_field))
                    .child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(px(thumb_top))
                            .w(px(5.0))
                            .h(px(thumb_h))
                            .rounded_full()
                            .bg(rgb(if max_y > 0.0 {
                                theme.fg_dim
                            } else {
                                theme.border
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(18.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .text_size(px(9.0))
                    .text_color(rgb(theme.fg_dim))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(theme.bg_hover)).text_color(rgb(theme.fg)))
                    .clickable(cx.listener(|this, _, _, cx| {
                        this.scroll_active_dialog_by(90.0, cx);
                    }))
                    .child("▼"),
            );

        div()
            .id("edgeterm-modal-card")
            .flex()
            .flex_col()
            .w(px(width))
            .max_w(px((self.window_size.0 - 40.0).max(280.0)))
            .max_h(px((self.window_size.1 - 56.0).max(280.0)))
            .bg(rgb(theme.bg_panel))
            .border_1()
            .border_color(rgb(if self.dialog_attention {
                theme.red
            } else {
                theme.menu_border
            }))
            .rounded_md()
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, _| {})
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .child(heading)
                    .child(
                        div()
                            .size(px(26.0))
                            .flex_shrink_0()
                            .rounded_md()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.0))
                            .text_color(rgb(theme.fg_dim))
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(theme.bg_hover)).text_color(rgb(theme.fg)))
                            .clickable(cx.listener(|this, _, _, cx| this.cancel_dialog(cx)))
                            .child("✕"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_grow(1.0)
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .child(
                        div()
                            .id("dialog-body")
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            .overflow_y_scroll()
                            .track_scroll(&handle)
                            .pl_4()
                            .py_3()
                            .pr_2()
                            .child(body),
                    )
                    .child(scrollbar),
            )
            .child(footer_row)
            .into_any_element()
    }

    fn scroll_active_dialog_by(&self, delta: f32, cx: &mut Context<Self>) {
        let handle = self.active_dialog_scroll();
        let max_y = f32::from(handle.max_offset().y).max(0.0);
        let next = (f32::from(handle.offset().y) - delta).clamp(-max_y, 0.0);
        handle.set_offset(gpui::point(px(0.0), px(next)));
        cx.notify();
    }

    fn dialog_field(
        &self,
        key: &str,
        label: &str,
        secret: bool,
        show_secret: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.dialog_field_with_placeholder(key, label, "", secret, show_secret, theme, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn dialog_field_with_placeholder(
        &self,
        key: &str,
        label: &str,
        placeholder: &str,
        secret: bool,
        show_secret: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.form.active.as_deref() == Some(key);
        let value = self.form.get(key).to_string();
        let display = if secret && !show_secret {
            "•".repeat(value.chars().count().min(60))
        } else {
            value.clone()
        };
        let cursor = self
            .form
            .values
            .get(key)
            .map(|text| text.cursor)
            .unwrap_or(0);
        let (before, mut preedit, after) =
            self.field_parts(&display, cursor, active && self.dialog.is_some());
        if secret && !show_secret && !preedit.is_empty() {
            preedit = "•".repeat(preedit.chars().count());
        }
        let showing_preedit = !preedit.is_empty();
        let key_owned = key.to_string();
        let mut input = div()
            .flex()
            .flex_row()
            .items_center()
            .h(px(30.0))
            .px_2()
            .rounded_md()
            .bg(rgb(theme.bg_field))
            .border_1()
            .border_color(rgb(if active { theme.accent } else { theme.border }))
            .text_color(rgb(theme.fg))
            .text_size(px(12.0))
            .overflow_hidden()
            .whitespace_nowrap()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.form.focus(&key_owned);
                    this.focus_kind = FocusKind::Dialog;
                    this.dialog_attention = false;
                    cx.notify();
                }),
            )
            .child(before);
        if !preedit.is_empty() {
            input = input.child(
                div()
                    .text_color(rgb(theme.accent))
                    .underline()
                    .child(preedit),
            );
        }
        input = input
            .child(div().w(px(1.0)).h(px(14.0)).bg(rgb(if active {
                theme.accent
            } else {
                theme.bg_field
            })))
            .child(after);
        if display.is_empty() && !showing_preedit && !placeholder.is_empty() {
            input = input.child(
                div()
                    .ml(px(-1.0))
                    .text_color(rgb(theme.fg_faint))
                    .truncate()
                    .child(self.tr(placeholder).to_string()),
            );
        }
        input = input.child(div().flex_1());
        div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(self.tr(label).to_string()),
            )
            .child(input)
            .into_any_element()
    }

    fn dialog_checkbox(
        &self,
        key: &str,
        label: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let checked = self.form.bool(key);
        let key_owned = key.to_string();
        div()
            .flex()
            .flex_row()
            .items_start()
            .gap_2()
            .min_h(px(22.0))
            .flex_1()
            .min_w(px(0.0))
            .cursor_pointer()
            .clickable(cx.listener(move |this, _, _, cx| {
                this.session_dialog_toggle(&key_owned, cx);
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .mt(px(1.0))
                    .size(px(15.0))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if checked {
                        theme.accent
                    } else {
                        theme.border_strong
                    }))
                    .bg(rgb(if checked {
                        theme.accent
                    } else {
                        theme.bg_field
                    }))
                    .text_color(rgb(theme.accent_contrast))
                    .text_size(px(11.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if checked { "✓" } else { "" }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_color(rgb(theme.fg))
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .child(self.tr(label).to_string()),
            )
            .into_any_element()
    }

    fn dialog_select_box(&self, label: &str, value: String, theme: Theme) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(self.tr(label).to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(30.0))
                    .px_2()
                    .rounded_md()
                    .bg(rgb(theme.bg_field))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .text_color(rgb(theme.fg))
                    .text_size(px(12.0))
                    .cursor_pointer()
                    .hover(move |style| {
                        style
                            .bg(rgb(theme.bg_hover))
                            .border_color(rgb(theme.border_strong))
                    })
                    .child(div().flex_1().min_w(px(0.0)).truncate().child(value))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(rgb(theme.fg_faint))
                            .text_size(px(10.0))
                            .child("▾"),
                    ),
            )
    }

    fn session_card(
        &self,
        icon: &str,
        title: &str,
        subtitle: &str,
        content: Vec<AnyElement>,
        theme: Theme,
    ) -> Div {
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p_3()
            .rounded_md()
            .bg(rgb(theme.bg_panel_alt))
            .border_1()
            .border_color(rgb(theme.border));
        card = card.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(rgb(theme.fg_dim))
                        .child(icon.to_string()),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(theme.fg))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(self.tr(title).to_string()),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(rgb(theme.fg_faint))
                        .truncate()
                        .child(self.tr(subtitle).to_string()),
                ),
        );
        for child in content {
            card = card.child(child);
        }
        card
    }

    fn session_note(&self, text: &str, warning: bool, theme: Theme) -> Div {
        div()
            .flex()
            .flex_row()
            .items_start()
            .gap_2()
            .px_3()
            .py_2()
            .w_full()
            .rounded_md()
            .bg(rgb(theme.bg_field))
            .border_1()
            .border_color(rgb(if warning { theme.yellow } else { theme.border }))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(rgb(if warning { theme.yellow } else { theme.accent }))
                    .child(if warning { "⚠" } else { "ⓘ" }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.0))
                    .line_height(gpui::relative(1.35))
                    .text_color(rgb(theme.fg_dim))
                    .child(self.error_text(text)),
            )
    }

    fn session_subkind_picker(
        &self,
        current: SessionKind,
        options: &'static [SessionKind],
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut row = div().flex().flex_row().items_center().gap_2();
        for option in options {
            let selected = current == *option;
            let label = match option {
                SessionKind::Ssh => "SSH",
                SessionKind::Telnet => "Telnet",
                SessionKind::Sftp => "SFTP (over SSH)",
                SessionKind::Ftp => "FTP",
                _ => crate::state::kind_label(*option),
            };
            row = row.child(
                div()
                    .h(px(26.0))
                    .px_3()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .border_1()
                    .bg(rgb(if selected {
                        theme.accent
                    } else {
                        theme.bg_field
                    }))
                    .border_color(rgb(if selected { theme.accent } else { theme.border }))
                    .text_color(rgb(if selected {
                        theme.accent_contrast
                    } else {
                        theme.fg
                    }))
                    .text_size(px(11.0))
                    .cursor_pointer()
                    .clickable(cx.listener(move |this, _, _, cx| {
                        this.session_dialog_set_kind(*option, cx);
                    }))
                    .child(self.tr(label).to_string()),
            );
        }
        row
    }

    fn session_text_fields(
        &self,
        with_locale: bool,
        kind: SessionKind,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let encoding = self.form.get("encoding").to_string();
        let encoding_label = match encoding.as_str() {
            "" | "utf-8" => "UTF-8".to_string(),
            "gb18030" => "GB18030 — Chinese (Simplified)".to_string(),
            "gbk" => "GBK — Chinese".to_string(),
            "big5" => "Big5 — Traditional Chinese".to_string(),
            "shift_jis" => "Shift_JIS — Japanese".to_string(),
            "euc-jp" => "EUC-JP — Japanese".to_string(),
            "euc-kr" => "EUC-KR — Korean".to_string(),
            "windows-1252" => "Windows-1252 — Western European".to_string(),
            "windows-1251" => "Windows-1251 — Cyrillic".to_string(),
            "koi8-r" => "KOI8-R — Cyrillic".to_string(),
            other => other.to_string(),
        };
        let backspace = self.form.get("backspace").to_string();
        let backspace_label = if backspace == "controlH" {
            "^H (BS, 0x08)"
        } else {
            "^? (DEL, 0x7f)"
        };
        out.push(
            two_col(
                self.dialog_select_box("Encoding", self.tr(&encoding_label).to_string(), theme)
                    .clickable(cx.listener(|this, _, _, cx| {
                        this.session_dialog_cycle_encoding(true, cx);
                    }))
                    .into_any_element(),
                self.dialog_select_box("Backspace sends", backspace_label.to_string(), theme)
                    .clickable(cx.listener(|this, _, _, cx| {
                        let next = if this.form.get("backspace") == "controlH" {
                            "delete"
                        } else {
                            "controlH"
                        };
                        this.form.set("backspace", next);
                        cx.notify();
                    }))
                    .into_any_element(),
            )
            .into_any_element(),
        );
        if with_locale {
            out.push(
                two_col(
                    self.dialog_field_with_placeholder(
                        "locale",
                        "Locale",
                        "Automatic",
                        false,
                        true,
                        theme,
                        cx,
                    ),
                    div().into_any_element(),
                )
                .into_any_element(),
            );
            let text = if kind == SessionKind::Ssh {
                "The locale is sent as LANG when the shell starts, so a server with AcceptEnv LANG prints file names in UTF-8 instead of octal escapes. Empty keeps the server's default."
            } else {
                "The locale becomes the shell's LANG. Empty inherits the environment, with a UTF-8 locale filled in when the environment names none."
            };
            out.push(self.session_note(text, false, theme).into_any_element());
        }
        out
    }

    fn session_auth_fields(
        &self,
        state: &SessionDialogState,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let auth = self.form.get("auth").to_string();
        let mut buttons = div().flex().flex_row().items_center().gap_2().w_full();
        for (key, label) in [
            ("password", "Password"),
            ("key", "Public key"),
            ("agent", "SSH agent"),
        ] {
            let selected = auth == key;
            buttons = buttons.child(
                div()
                    .h(px(28.0))
                    .px_3()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .border_1()
                    .bg(rgb(if selected {
                        theme.accent
                    } else {
                        theme.bg_field
                    }))
                    .border_color(rgb(if selected { theme.accent } else { theme.border }))
                    .text_color(rgb(if selected {
                        theme.accent_contrast
                    } else {
                        theme.fg
                    }))
                    .text_size(px(11.0))
                    .cursor_pointer()
                    .clickable(cx.listener(move |this, _, _, cx| {
                        this.session_dialog_set_auth(key, cx);
                    }))
                    .child(self.tr(label).to_string()),
            );
        }
        if auth != "agent" {
            buttons = buttons.child(
                modal_button(
                    self.tr(if state.show_secrets { "Hide" } else { "Show" }),
                    theme,
                )
                .h(px(28.0))
                .clickable(cx.listener(|this, _, _, cx| {
                    this.session_dialog_toggle_secrets(cx);
                })),
            );
        }
        out.push(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .w_full()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(theme.fg_dim))
                        .child(self.tr("Authentication").to_string()),
                )
                .child(buttons)
                .into_any_element(),
        );
        match auth.as_str() {
            "key" => {
                out.push(
                    two_col(
                        self.dialog_field_with_placeholder(
                            "private_key_path",
                            "Private key",
                            "~/.ssh/id_ed25519",
                            false,
                            true,
                            theme,
                            cx,
                        ),
                        self.dialog_field_with_placeholder(
                            "passphrase",
                            "Passphrase",
                            "Optional",
                            true,
                            state.show_secrets,
                            theme,
                            cx,
                        ),
                    )
                    .into_any_element(),
                );
            }
            "agent" => {}
            _ => {
                let placeholder = if state.editing_id.is_some() {
                    "Leave blank to keep saved password"
                } else {
                    "Ask on connect"
                };
                out.push(
                    self.dialog_field_with_placeholder(
                        "password",
                        "Password",
                        placeholder,
                        true,
                        state.show_secrets,
                        theme,
                        cx,
                    )
                    .into_any_element(),
                );
            }
        }
        out
    }

    fn session_jump_fields(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let label = self.session_dialog_jump_label();
        out.push(
            self.dialog_select_box("Jump host", label, theme)
                .clickable(cx.listener(|this, _, _, cx| {
                    this.session_dialog_cycle_jump(cx);
                }))
                .into_any_element(),
        );
        if self.session_dialog_jump_missing() {
            out.push(
                self.session_note(
                    "The selected jump session no longer exists or would loop back here; saving clears it.",
                    true,
                    theme,
                )
                .into_any_element(),
            );
        }
        out.push(
            self.session_note(
                "Connect through a saved SSH session (ProxyJump) to reach a host that is only visible from its network.",
                false,
                theme,
            )
            .into_any_element(),
        );
        out
    }

    fn session_compat_fields(
        &self,
        kind: SessionKind,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = vec![
            self.dialog_checkbox(
                "legacy_compat",
                "Legacy device compatibility (SHA-1 kex, CBC, ssh-rsa, non-standard host keys)",
                theme,
                cx,
            )
            .into_any_element(),
        ];
        if kind == SessionKind::Ssh {
            out.push(
                self.dialog_checkbox(
                    "auto_sftp",
                    "Connect SFTP automatically (browse this server's files in the Filer)",
                    theme,
                    cx,
                )
                .into_any_element(),
            );
        }
        if self.form.bool("legacy_compat") {
            out.push(
                self.session_note(
                    "This compatibility mode accepts cryptography old firmware can do — SHA-1 algorithms, or host keys encoded in violation of RFC 4251. Keep it off unless this device needs it.",
                    true,
                    theme,
                )
                .into_any_element(),
            );
            if kind == SessionKind::Ssh && !self.form.bool("auto_sftp") {
                out.push(
                    self.session_note(
                        "SFTP stays off for legacy devices because their SFTP subsystem may hang or be missing. Tick the box above to browse the server's files anyway.",
                        false,
                        theme,
                    )
                    .into_any_element(),
                );
            }
        }
        out
    }

    fn session_behavior_fields(
        &self,
        kind: SessionKind,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let is_file = matches!(kind, SessionKind::Sftp | SessionKind::Ftp);
        if !is_file {
            out.push(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap_4()
                    .w_full()
                    .child(self.dialog_checkbox(
                        "confirm_close",
                        "Confirm before closing a session",
                        theme,
                        cx,
                    ))
                    .child(self.dialog_checkbox(
                        "record",
                        "Record this session's output to a file",
                        theme,
                        cx,
                    ))
                    .into_any_element(),
            );
            if self.form.bool("record") {
                let default_dir = self.service.default_recording_dir();
                let placeholder = if default_dir.is_empty() {
                    "Default folder".to_string()
                } else {
                    default_dir
                };
                out.push(
                    div()
                        .flex()
                        .flex_row()
                        .items_end()
                        .gap_2()
                        .w_full()
                        .child(self.dialog_field_with_placeholder(
                            "record_dir",
                            "Folder",
                            &placeholder,
                            false,
                            true,
                            theme,
                            cx,
                        ))
                        .child(modal_button(self.tr("Browse…"), theme).clickable(
                            cx.listener(|this, _, _, cx| this.session_dialog_browse_record_dir(cx)),
                        ))
                        .into_any_element(),
                );
                let name = self.form.get("name").trim();
                let file_name = if name.is_empty() {
                    self.session_dialog_default_name()
                } else {
                    name.to_string()
                };
                let sample = format!("{file_name}_<date>_<time>.log");
                out.push(
                    div()
                        .text_color(rgb(theme.fg_dim))
                        .text_size(px(11.0))
                        .child(self.tr_args(
                            "Each connection starts a new file, named {file}.",
                            &[("file", &sample)],
                        ))
                        .into_any_element(),
                );
                out.push(
                    self.session_note(
                        "The file is the raw output the terminal received, escape sequences included, so it replays in a terminal with cat. What you type appears only as the far end echoes it, so a password entered without echo is not recorded.",
                        false,
                        theme,
                    )
                    .into_any_element(),
                );
            }
        } else {
            out.push(self.dialog_checkbox(
                "confirm_close",
                "Confirm before closing a session",
                theme,
                cx,
            ));
        }
        out
    }

    fn render_session_dialog(
        &self,
        state: &SessionDialogState,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kind = state.kind;
        let show_secrets = state.show_secrets;
        let editing = state.editing_id.is_some();
        let busy = state.connecting_tab_id.is_some();

        // Card 1: protocol cards + identity + color + group.
        let mut cards = div().flex().flex_row().gap_2().w_full();
        for (option, label, hint, icon) in [
            (SessionKind::Ssh, "SSH / Telnet", "Remote shell", "▤"),
            (SessionKind::Sftp, "(S)FTP", "File transfer", "⇅"),
            (SessionKind::Local, "Shell", "Local shell", ">_"),
            (SessionKind::Serial, "Serial", "Device port", "≡"),
        ] {
            let active = group_category(kind) == group_category(option);
            cards = cards.child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(if active {
                        theme.accent_soft
                    } else {
                        theme.bg_field
                    }))
                    .border_1()
                    .border_color(rgb(if active { theme.accent } else { theme.border }))
                    .cursor_pointer()
                    .clickable(cx.listener(move |this, _, _, cx| {
                        this.session_dialog_select_protocol(option, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .text_color(rgb(if active {
                                        theme.accent
                                    } else {
                                        theme.fg_dim
                                    }))
                                    .child(icon.to_string()),
                            )
                            .child(
                                div()
                                    .text_color(rgb(theme.fg))
                                    .text_size(px(12.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(self.tr(label).to_string()),
                            ),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme.fg_faint))
                            .text_size(px(10.0))
                            .truncate()
                            .child(self.tr(hint).to_string()),
                    ),
            );
        }
        let protocol_field = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w_full()
            .child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(self.tr("Protocol").to_string()),
            )
            .child(cards)
            .into_any_element();

        let default_name = self.session_dialog_default_name();
        let name_field = self.dialog_field_with_placeholder(
            "name",
            "Name",
            &default_name,
            false,
            true,
            theme,
            cx,
        );

        let current_color = self.form.get("color").to_string();
        let mut color_rows = div().flex().flex_col().gap(px(6.0));
        for chunk in SESSION_COLORS.chunks(8) {
            let mut row = div().flex().flex_row().gap_2();
            for color in chunk {
                let value = color.to_string();
                let selected = current_color == *color;
                row = row.child(
                    div()
                        .size(px(19.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(if selected {
                            theme.fg
                        } else {
                            theme.bg_panel_alt
                        }))
                        .bg(rgb(
                            crate::state::color_hex_to_u32(color).unwrap_or(theme.fg_faint)
                        ))
                        .cursor_pointer()
                        .clickable(cx.listener(move |this, _, _, cx| {
                            this.session_dialog_set_color(Some(value.clone()), cx);
                        })),
                );
            }
            color_rows = color_rows.child(row);
        }
        let color_field = div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .w_full()
            .child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(self.tr("Color").to_string()),
            )
            .child(color_rows)
            .into_any_element();

        let group_select = self
            .dialog_select_box("Group", self.session_dialog_group_label(), theme)
            .clickable(cx.listener(|this, _, _, cx| {
                this.session_dialog_cycle_group(cx);
            }))
            .into_any_element();
        let mut identity_fields = vec![
            protocol_field,
            two_col(name_field, color_field).into_any_element(),
            group_select,
        ];
        if crate::state::flattened_group_choices(&self.groups, kind).is_empty() {
            identity_fields.push(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(
                        self.tr("Right-click a heading in the Session panel to create groups.")
                            .to_string(),
                    )
                    .into_any_element(),
            );
        }

        let mut sections = vec![self.session_card(
            "▣",
            "Session",
            "Identity and protocol",
            identity_fields,
            theme,
        )];
        match kind {
            SessionKind::Local => {
                let mut fields = vec![
                    two_col(
                        self.dialog_field_with_placeholder(
                            "shell",
                            "Shell",
                            if cfg!(target_os = "windows") {
                                "%COMSPEC%"
                            } else {
                                "$SHELL"
                            },
                            false,
                            true,
                            theme,
                            cx,
                        ),
                        self.dialog_field_with_placeholder(
                            "cwd",
                            "Directory",
                            "Home directory",
                            false,
                            true,
                            theme,
                            cx,
                        ),
                    )
                    .into_any_element(),
                ];
                fields.extend(self.session_text_fields(true, kind, theme, cx));
                sections.push(self.session_card(
                    ">_",
                    "Local shell",
                    "Process and working directory",
                    fields,
                    theme,
                ));
            }
            SessionKind::Serial => {
                let data_bits = self.form.get("data_bits").trim().to_string();
                let stop_bits = self.form.get("stop_bits").trim().to_string();
                let parity_code = match self.form.get("parity") {
                    "odd" => "O",
                    "even" => "E",
                    _ => "N",
                };
                let flow = self.form.get("flow_control").to_string();
                let current_port = self.form.get("port_name").to_string();
                let selected_desc = self
                    .serial_ports
                    .iter()
                    .find(|p| p.port_name == current_port)
                    .and_then(|p| p.description.clone());
                let port_value = if current_port.is_empty() {
                    self.tr("Select a port…").to_string()
                } else {
                    current_port.clone()
                };
                let port_hint = if let Some(desc) = selected_desc {
                    desc
                } else if self.serial_ports.is_empty() {
                    self.tr("No serial ports detected. Refresh to scan again.")
                        .to_string()
                } else {
                    self.tr("Choose a detected COM or TTY device.").to_string()
                };
                let data_label = format!("{data_bits} {}", self.tr("bits"));
                let stop_label = if stop_bits == "2" {
                    format!("2 {}", self.tr("bits"))
                } else {
                    format!("1 {}", self.tr("bit"))
                };
                let parity_label = match self.form.get("parity") {
                    "odd" => self.tr("Odd (O)").to_string(),
                    "even" => self.tr("Even (E)").to_string(),
                    _ => self.tr("None (N)").to_string(),
                };
                let flow_value_label = match flow.as_str() {
                    "software" => self.tr("XON/XOFF (software)").to_string(),
                    "hardware" => self.tr("RTS/CTS (hardware)").to_string(),
                    _ => self.tr("None").to_string(),
                };
                let mut fields = vec![
                    div()
                        .flex()
                        .flex_row()
                        .items_end()
                        .gap_2()
                        .w_full()
                        .child(self.dialog_select_box("Port", port_value, theme).clickable(
                            cx.listener(|this, _, _, cx| {
                                this.session_dialog_cycle_select("port_name", cx);
                            }),
                        ))
                        .child(
                            modal_button(self.tr("Refresh"), theme).clickable(cx.listener(
                                |this, _, _, cx| this.session_dialog_refresh_serial_ports(cx),
                            )),
                        )
                        .into_any_element(),
                    self.session_note(&port_hint, self.serial_ports.is_empty(), theme)
                        .into_any_element(),
                    div()
                        .flex()
                        .flex_row()
                        .items_end()
                        .gap_2()
                        .w_full()
                        .child(self.dialog_field_with_placeholder(
                            "baud_rate",
                            "Baud rate",
                            "115200",
                            false,
                            true,
                            theme,
                            cx,
                        ))
                        .child(
                            modal_button(self.tr("Common…"), theme).clickable(cx.listener(
                                |this, _, _, cx| {
                                    this.session_dialog_cycle_select("baud_rate", cx);
                                },
                            )),
                        )
                        .into_any_element(),
                    div()
                        .text_color(rgb(theme.fg_dim))
                        .text_size(px(11.0))
                        .child(
                            self.tr("Select a common value or enter any custom positive integer.")
                                .to_string(),
                        )
                        .into_any_element(),
                    two_col(
                        self.dialog_select_box("Data bits", data_label, theme)
                            .clickable(cx.listener(|this, _, _, cx| {
                                this.session_dialog_cycle_select("data_bits", cx);
                            }))
                            .into_any_element(),
                        self.dialog_select_box("Stop bits", stop_label, theme)
                            .clickable(cx.listener(|this, _, _, cx| {
                                this.session_dialog_cycle_select("stop_bits", cx);
                            }))
                            .into_any_element(),
                    )
                    .into_any_element(),
                    two_col(
                        self.dialog_select_box("Parity", parity_label, theme)
                            .clickable(cx.listener(|this, _, _, cx| {
                                this.session_dialog_cycle_select("parity", cx);
                            }))
                            .into_any_element(),
                        self.dialog_select_box("Flow control", flow_value_label, theme)
                            .clickable(cx.listener(|this, _, _, cx| {
                                this.session_dialog_cycle_select("flow_control", cx);
                            }))
                            .into_any_element(),
                    )
                    .into_any_element(),
                ];
                fields.extend(self.session_text_fields(false, kind, theme, cx));
                sections.push(self.session_card(
                    "≡",
                    "Serial connection",
                    &format!("{data_bits}-{parity_code}-{stop_bits}"),
                    fields,
                    theme,
                ));
            }
            SessionKind::Ssh | SessionKind::Telnet => {
                let is_ssh = kind == SessionKind::Ssh;
                let mut fields = vec![
                    self.session_subkind_picker(
                        kind,
                        &[SessionKind::Ssh, SessionKind::Telnet],
                        theme,
                        cx,
                    )
                    .into_any_element(),
                    div()
                        .flex()
                        .flex_row()
                        .items_end()
                        .gap_3()
                        .w_full()
                        .child(self.dialog_field_with_placeholder(
                            "host",
                            "Host",
                            if is_ssh { "example.com" } else { "192.168.1.1" },
                            false,
                            true,
                            theme,
                            cx,
                        ))
                        .child(div().w(px(104.0)).flex_shrink_0().child(
                            self.dialog_field_with_placeholder(
                                "port",
                                "Port",
                                if is_ssh { "22" } else { "23" },
                                false,
                                true,
                                theme,
                                cx,
                            ),
                        ))
                        .into_any_element(),
                    self.dialog_field_with_placeholder(
                        "username", "Username", "Optional", false, true, theme, cx,
                    )
                    .into_any_element(),
                ];
                if is_ssh {
                    fields.extend(self.session_auth_fields(state, theme, cx));
                    fields.extend(self.session_jump_fields(theme, cx));
                    fields.extend(self.session_compat_fields(kind, theme, cx));
                } else {
                    fields.push(
                        div()
                            .flex()
                            .flex_row()
                            .items_end()
                            .gap_2()
                            .w_full()
                            .child(self.dialog_field_with_placeholder(
                                "password",
                                "Password",
                                if editing {
                                    "Leave blank to keep the saved password"
                                } else {
                                    "Ask on connect"
                                },
                                true,
                                show_secrets,
                                theme,
                                cx,
                            ))
                            .child(
                                modal_button(
                                    self.tr(if show_secrets { "Hide" } else { "Show" }),
                                    theme,
                                )
                                .clickable(cx.listener(
                                    |this, _, _, cx| {
                                        this.session_dialog_toggle_secrets(cx);
                                    },
                                )),
                            )
                            .into_any_element(),
                    );
                    fields.push(
                        self.session_note(
                            "When the device prints a login prompt (Username:, login:, Password:) within a minute of connecting, the saved answer is typed for you, once. Leave a field empty to type it yourself.",
                            false,
                            theme,
                        )
                        .into_any_element(),
                    );
                    fields.extend(self.session_text_fields(false, kind, theme, cx));
                    fields.push(
                        self.session_note(
                            "Port 23 opens with the usual telnet negotiation. On any other port the connection stays plain until the server negotiates, so text services such as HTTP or SMTP can be tested too; lines are edited and echoed locally until the server echoes them itself.",
                            false,
                            theme,
                        )
                        .into_any_element(),
                    );
                    fields.push(
                        self.session_note(
                            "Telnet sends everything you type, passwords included, without encryption. Use it only on a trusted network — choose SSH when the device supports it.",
                            true,
                            theme,
                        )
                        .into_any_element(),
                    );
                }
                if is_ssh {
                    fields.extend(self.session_text_fields(true, kind, theme, cx));
                }
                sections.push(self.session_card(
                    if is_ssh { "▤" } else { "⌁" },
                    if is_ssh {
                        "SSH connection"
                    } else {
                        "Telnet connection"
                    },
                    if is_ssh {
                        "Server and authentication"
                    } else {
                        "Telnet · login typed at the server's prompt · unencrypted"
                    },
                    fields,
                    theme,
                ));
            }
            SessionKind::Sftp | SessionKind::Ftp => {
                let is_sftp = kind == SessionKind::Sftp;
                let mut fields = vec![
                    self.session_subkind_picker(
                        kind,
                        &[SessionKind::Sftp, SessionKind::Ftp],
                        theme,
                        cx,
                    )
                    .into_any_element(),
                    div()
                        .flex()
                        .flex_row()
                        .items_end()
                        .gap_3()
                        .w_full()
                        .child(self.dialog_field_with_placeholder(
                            "host",
                            "Host",
                            if is_sftp {
                                "sftp.example.com"
                            } else {
                                "ftp.example.com"
                            },
                            false,
                            true,
                            theme,
                            cx,
                        ))
                        .child(div().w(px(104.0)).flex_shrink_0().child(
                            self.dialog_field_with_placeholder(
                                "port",
                                "Port",
                                if is_sftp { "22" } else { "21" },
                                false,
                                true,
                                theme,
                                cx,
                            ),
                        ))
                        .into_any_element(),
                ];
                fields.push(
                    self.dialog_field_with_placeholder(
                        "username",
                        "Username",
                        if is_sftp { "user" } else { "anonymous" },
                        false,
                        true,
                        theme,
                        cx,
                    )
                    .into_any_element(),
                );
                if is_sftp {
                    fields.extend(self.session_auth_fields(state, theme, cx));
                    fields.extend(self.session_jump_fields(theme, cx));
                    fields.extend(self.session_compat_fields(kind, theme, cx));
                } else {
                    fields.push(
                        div()
                            .flex()
                            .flex_row()
                            .items_end()
                            .gap_2()
                            .w_full()
                            .child(self.dialog_field_with_placeholder(
                                "password",
                                "Password",
                                "Optional for anonymous FTP",
                                true,
                                show_secrets,
                                theme,
                                cx,
                            ))
                            .child(
                                modal_button(
                                    self.tr(if show_secrets { "Hide" } else { "Show" }),
                                    theme,
                                )
                                .clickable(cx.listener(
                                    |this, _, _, cx| {
                                        this.session_dialog_toggle_secrets(cx);
                                    },
                                )),
                            )
                            .into_any_element(),
                    );
                    fields.push(
                        self.session_note(
                            "Standard FTP sends credentials and file contents without encryption. Use it only on a trusted network — choose SFTP when transport security is required.",
                            true,
                            theme,
                        )
                        .into_any_element(),
                    );
                }
                sections.push(self.session_card(
                    "⇅",
                    "(S)FTP connection",
                    if is_sftp {
                        "SFTP · encrypted file transfer over SSH"
                    } else {
                        "FTP · passive mode · unencrypted"
                    },
                    fields,
                    theme,
                ));
            }
        }
        sections.push(self.session_card(
            "⚙",
            "Session behavior",
            "Closing and recording",
            self.session_behavior_fields(kind, theme, cx),
            theme,
        ));

        let mut body = div().flex().flex_col().gap_3();
        for section in sections {
            body = body.child(section);
        }
        if let Some(error) = &state.error {
            body = body.child(self.session_note(error, true, theme));
        }

        let mut buttons: Vec<AnyElement> = vec![
            modal_button(self.tr("Cancel"), theme)
                .clickable(cx.listener(|this, _, _, cx| this.cancel_dialog(cx)))
                .into_any_element(),
        ];
        if state.save_tab_id.is_some() {
            if busy {
                buttons.push(modal_primary_button(self.tr("Saving…"), theme).into_any_element());
            } else {
                buttons.push(
                    modal_primary_button(self.tr("Save"), theme)
                        .clickable(
                            cx.listener(|this, _, _, cx| this.session_dialog_save(false, cx)),
                        )
                        .into_any_element(),
                );
            }
        } else {
            if !busy {
                buttons.push(
                    modal_button(self.tr("Save"), theme)
                        .clickable(
                            cx.listener(|this, _, _, cx| this.session_dialog_save(false, cx)),
                        )
                        .into_any_element(),
                );
            }
            if busy {
                buttons
                    .push(modal_primary_button(self.tr("Connecting…"), theme).into_any_element());
            } else {
                buttons.push(
                    modal_primary_button(self.tr("Connect"), theme)
                        .clickable(cx.listener(|this, _, _, cx| this.session_dialog_save(true, cx)))
                        .into_any_element(),
                );
            }
        }
        let title = if state.save_tab_id.is_some() {
            "Save Session"
        } else if state.editing_id.is_some() {
            "Edit Session"
        } else {
            "New Session"
        };
        self.modal_card_panel(
            self.tr(title),
            Some(self.session_dialog_summary()),
            620.0,
            theme,
            body.into_any_element(),
            buttons,
            cx,
        )
    }

    fn render_host_key_dialog(
        &self,
        change: &edgeterm_core::model::HostKeyChange,
        session_id: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = session_id.to_string();
        let change_id = change.id.clone();
        let key_file = match change.key_type.as_str() {
            "ssh-rsa" => "/etc/ssh/ssh_host_rsa_key.pub",
            "ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384" | "ecdsa-sha2-nistp521" => {
                "/etc/ssh/ssh_host_ecdsa_key.pub"
            }
            "ssh-ed25519" => "/etc/ssh/ssh_host_ed25519_key.pub",
            other => other,
        };
        let hint = self.tr_args(
            "On the server, run {command} to read the fingerprint it presents.",
            &[("command", &format!("ssh-keygen -lf {key_file}"))],
        );
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(12.0))
            .child(
                div()
                    .text_color(rgb(theme.fg))
                    .child(self.tr_args(
                        "host key for {host}:{port} has changed: the server now presents {fingerprint}, which does not match {path} line {line}",
                        &[
                            ("host", change.host.as_str()),
                            ("port", &change.port.to_string()),
                            ("fingerprint", change.fingerprint.as_str()),
                            ("path", change.known_hosts.as_str()),
                            ("line", &change.line.to_string()),
                        ],
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_sm()
                    .bg(rgb(theme.bg_field))
                    .child(muted(
                        self.tr_args(
                            "Host: {value}",
                            &[("value", &format!("{}:{}", change.host, change.port))],
                        ),
                        theme,
                    ))
                    .child(muted(
                        self.tr_args("Key type: {value}", &[("value", change.key_type.as_str())]),
                        theme,
                    ))
                    .child(
                        div()
                            .text_color(rgb(theme.yellow))
                            .text_size(px(11.0))
                            .child(change.fingerprint.clone()),
                    )
                    .child(muted(
                        self.tr_args(
                            "Known hosts: {value}",
                            &[(
                                "value",
                                &format!("{}:{}", change.known_hosts, change.line),
                            )],
                        ),
                        theme,
                    ))
                    .child(
                        div()
                            .text_color(rgb(theme.fg_faint))
                            .text_size(px(10.0))
                            .child(change.public_key.clone()),
                    ),
            )
            .child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(self.tr(
                    "Only accept the new key after verifying it with the server's administrator.",
                )),
            )
            .child(
                div()
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(10.0))
                    .child(hint),
            )
            .into_any_element();
        let buttons = div()
            .flex()
            .flex_row()
            .gap_2()
            .child(
                ui_button(self.tr("Reject"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.cancel_dialog(cx);
                })),
            )
            .child(
                accent_button(self.tr("Accept and Reconnect"), theme).clickable(cx.listener(
                    move |this, _, window, cx| {
                        let _ = change_id;
                        let _ = id;
                        this.confirm_dialog(window, cx);
                    },
                )),
            )
            .into_any_element();
        self.dialog_panel(self.tr("Host Key Changed"), 560.0, theme, body, buttons)
    }

    fn render_auth_dialog(
        &self,
        prompt: &edgeterm_core::model::AuthPrompt,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = div().flex().flex_col().gap_2();
        body = body.child(
            div()
                .text_color(rgb(theme.fg_dim))
                .text_size(px(11.0))
                .child(format!("{} @ {}", prompt.username, prompt.address)),
        );
        if !prompt.name.is_empty() {
            body = body.child(div().text_size(px(12.0)).child(prompt.name.clone()));
        }
        if !prompt.instructions.is_empty() {
            body = body.child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(prompt.instructions.clone()),
            );
        }
        for (index, field) in prompt.prompts.iter().enumerate() {
            let key = format!("auth-{index}");
            let label = if field.prompt.trim().is_empty() {
                self.tr("Response").to_string()
            } else {
                field.prompt.clone()
            };
            body = body.child(self.dialog_field(&key, &label, !field.echo, false, theme, cx));
        }
        body = body.child(
            div()
                .text_color(rgb(theme.fg_faint))
                .text_size(px(10.0))
                .child(self.tr("Used for this login only; nothing is saved.")),
        );
        let buttons = div()
            .flex()
            .flex_row()
            .gap_2()
            .child(
                ui_button(self.tr("Cancel"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.cancel_dialog(cx);
                })),
            )
            .child(
                accent_button(self.tr("Continue"), theme)
                    .clickable(cx.listener(|this, _, window, cx| this.confirm_dialog(window, cx))),
            )
            .into_any_element();
        let title = if prompt.name.trim().is_empty() {
            self.tr("Verification Required").to_string()
        } else {
            prompt.name.trim().to_string()
        };
        self.dialog_panel(&title, 460.0, theme, body.into_any_element(), buttons)
    }

    fn render_close_confirm(
        &self,
        session_ids: &[String],
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ids = session_ids.to_vec();
        let mut sessions: Vec<&crate::state::SessionUi> = session_ids
            .iter()
            .filter_map(|id| self.sessions.get(id))
            .collect();
        if sessions.is_empty() {
            // Every pending tab disappeared before the prompt was rendered.
            return div().into_any_element();
        }
        let connecting = sessions
            .iter()
            .any(|s| s.state == crate::state::ConnState::Connecting);
        let connected = sessions
            .iter()
            .any(|s| s.state == crate::state::ConnState::Connected);
        let hint = match (connecting, connected, sessions.len() == 1) {
            (true, true, _) => self.tr(
                "Connected sessions will be disconnected and their terminal output discarded; connection attempts will be cancelled.",
            ),
            (true, false, true) => self.tr("The connection attempt will be cancelled."),
            (true, false, false) => self.tr("The connection attempts will be cancelled."),
            (false, _, true) => {
                self.tr("The session will be disconnected and its terminal output discarded.")
            }
            _ => self.tr(
                "The sessions will be disconnected and their terminal output discarded.",
            ),
        };
        let (title, body) = if sessions.len() == 1 {
            let session = sessions[0];
            let session_title = session.title();
            (
                "Close Session".to_string(),
                format!(
                    "{}\n{} · {}\n\n{}",
                    self.tr_args(
                        "Close “{name}”?",
                        &[("name", session_title.as_str())],
                    ),
                    session.protocol_label(),
                    session.address(),
                    hint
                ),
            )
        } else {
            let total = sessions.len();
            let listed = sessions.iter().take(6);
            let mut lines =
                vec![self.tr_args("Close {count} sessions?", &[("count", &total.to_string())])];
            for session in listed {
                lines.push(format!(
                    "  {} · {} · {}",
                    session.title(),
                    session.protocol_label(),
                    session.address()
                ));
            }
            if total > 6 {
                lines.push(format!(
                    "  {}",
                    self.tr_args("… and {count} more", &[("count", &(total - 6).to_string())])
                ));
            }
            lines.push(String::new());
            lines.push(hint.to_string());
            (
                self.tr_args("Close {count} Sessions", &[("count", &total.to_string())]),
                lines.join("\n"),
            )
        };
        sessions.clear();
        self.render_confirm(&title, &body, "Close", theme, cx, move |this, _, cx| {
            this.dialog = None;
            for id in ids.clone() {
                this.close_session_now(&id, cx);
            }
        })
    }

    fn render_confirm<F>(
        &self,
        title: &str,
        body: &str,
        confirm: &str,
        theme: Theme,
        cx: &mut Context<Self>,
        action: F,
    ) -> AnyElement
    where
        F: Fn(&mut Self, &mut gpui::Window, &mut Context<Self>) + 'static,
    {
        self.render_confirm_danger(title, body, confirm, false, theme, cx, action)
    }

    /// A confirmation dialog; `danger` paints the confirm button as
    /// destructive, matching the dialogs that delete or quit.
    #[allow(clippy::too_many_arguments)]
    fn render_confirm_danger<F>(
        &self,
        title: &str,
        body: &str,
        confirm: &str,
        danger: bool,
        theme: Theme,
        cx: &mut Context<Self>,
        action: F,
    ) -> AnyElement
    where
        F: Fn(&mut Self, &mut gpui::Window, &mut Context<Self>) + 'static,
    {
        let body = div()
            .text_color(rgb(theme.fg))
            .text_size(px(12.0))
            .child(self.tr(body).to_string())
            .into_any_element();
        let action = std::rc::Rc::new(action);
        let confirm_label = self.tr(confirm).to_string();
        let confirm_button = if danger {
            danger_button(confirm_label, theme)
        } else {
            accent_button(confirm_label, theme)
        };
        let buttons = div()
            .flex()
            .flex_row()
            .gap_2()
            .child(
                ui_button(self.tr("Cancel"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.cancel_dialog(cx);
                })),
            )
            .child(
                confirm_button.clickable(cx.listener(move |this, _, window, cx| {
                    action(this, window, cx);
                })),
            )
            .into_any_element();
        self.dialog_panel(title, 440.0, theme, body, buttons)
    }

    fn render_paste_warning(
        &self,
        session_id: &str,
        text: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = session_id;
        let lines: Vec<&str> = text.split('\n').collect();
        let line_count = lines.len();
        let char_count = text.chars().count();
        let unsafe_controls = text.chars().any(|c| {
            let code = c as u32;
            (code < 0x20 && !matches!(c, '\n' | '\r' | '\t')) || (0x7f..0xa0).contains(&code)
        });
        // Six rows of 120 columns, the same preview the dialog always showed.
        let preview: Vec<String> = lines
            .iter()
            .take(6)
            .map(|line| line.chars().take(120).collect())
            .collect();
        let remaining = line_count.saturating_sub(6);
        let mut body = div().flex().flex_col().gap_2().text_size(px(12.0));
        body = body.child(
            div()
                .text_color(rgb(theme.yellow))
                .child(if unsafe_controls {
                    self.tr(
                        "The clipboard contains control characters that can run commands.",
                    )
                    .to_string()
                } else {
                    self.tr_args(
                        "Pasting {lines} lines ({chars} characters). Everything after the first line runs as its own command.",
                        &[
                            ("lines", &line_count.to_string()),
                            ("chars", &char_count.to_string()),
                        ],
                    )
                }),
        );
        let mut preview_block = div()
            .flex()
            .flex_col()
            .max_h(px(180.0))
            .overflow_hidden()
            .p_2()
            .rounded_sm()
            .bg(rgb(theme.bg_field))
            .text_color(rgb(theme.fg_dim))
            .text_size(px(11.0));
        for line in &preview {
            preview_block =
                preview_block.child(div().whitespace_nowrap().truncate().child(line.clone()));
        }
        if remaining > 0 {
            preview_block =
                preview_block.child(div().text_color(rgb(theme.fg_faint)).child(self.tr_args(
                    "… and {count} more lines",
                    &[("count", &remaining.to_string())],
                )));
        }
        body = body.child(preview_block);
        let remember = self.paste_warning_remember;
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .clickable(cx.listener(|this, _, _, cx| {
                    this.paste_warning_remember = !this.paste_warning_remember;
                    cx.notify();
                }))
                .child(div().child(if remember { "☑" } else { "☐" }))
                .child(
                    div()
                        .text_color(rgb(theme.fg_dim))
                        .child(self.tr("Don’t warn me again")),
                ),
        );
        let buttons = div()
            .flex()
            .flex_row()
            .gap_2()
            .child(
                ui_button(self.tr("Cancel"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.cancel_dialog(cx);
                })),
            )
            .child(
                accent_button(self.tr("Paste Anyway"), theme).clickable(cx.listener(
                    move |this, _, _, cx| {
                        this.confirm_paste_warning(remember, cx);
                    },
                )),
            )
            .into_any_element();
        let title = if line_count > 1 {
            self.tr_args("Paste {lines} Lines", &[("lines", &line_count.to_string())])
        } else {
            self.tr("Paste Long Text").to_string()
        };
        self.dialog_panel(&title, 500.0, theme, body.into_any_element(), buttons)
    }

    fn render_input_dialog(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dialog::Input(dialog)) = self.dialog.as_ref() else {
            return div().into_any_element();
        };
        let title = dialog.title.clone();
        let fields = dialog.fields.clone();
        let error = dialog.error.clone();
        let mut body = div().flex().flex_col().gap_2();
        for field in &fields {
            body = body.child(self.dialog_field(
                &field.key,
                &field.label,
                field.secret,
                false,
                theme,
                cx,
            ));
        }
        if let Some(error) = error {
            let error = self.error_text(&error);
            body = body.child(
                div()
                    .text_color(rgb(theme.red))
                    .text_size(px(11.0))
                    .child(error),
            );
        }
        let buttons = div()
            .flex()
            .flex_row()
            .gap_2()
            .child(
                ui_button(self.tr("Cancel"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.cancel_dialog(cx);
                })),
            )
            .child(
                accent_button(self.tr("OK"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.submit_dialog_input(cx);
                })),
            )
            .into_any_element();
        self.dialog_panel(&title, 520.0, theme, body.into_any_element(), buttons)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_delete_profile_dialog(
        &self,
        id: &str,
        name: &str,
        kind: SessionKind,
        target: &str,
        scoped_commands: usize,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let command_suffix = match scoped_commands {
            0 => String::new(),
            1 => self.tr(" and its 1 saved Sender command").to_string(),
            n => {
                let count = n.to_string();
                self.tr_args(
                    " and its {count} saved Sender commands",
                    &[("count", count.as_str())],
                )
            }
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(12.0))
            .text_color(rgb(theme.fg))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .child(format!("{} ", self.tr("Delete")))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(name.to_string()),
                    )
                    .child("?"),
            )
            .child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(format!(
                        "{} · {target}",
                        self.tr(crate::state::kind_label(kind))
                    )),
            )
            .child(div().text_color(rgb(theme.fg_dim)).child(format!(
                "{}{}{}",
                self.tr("The saved session, any stored credentials for it"),
                command_suffix,
                self.tr(" will be removed. This cannot be undone.")
            )))
            .into_any_element();
        let owned_id = id.to_string();
        let buttons = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_grow(1.0)
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(10.0))
                    .child(self.tr_format(
                        "Enter {} · Esc {}",
                        &[self.tr("delete"), self.tr("cancel")],
                    )),
            )
            .child(
                ui_button(self.tr("Cancel"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.cancel_dialog(cx);
                })),
            )
            .child(
                danger_button(self.tr("Delete"), theme).clickable(cx.listener(
                    move |this, _, _, cx| {
                        this.dialog = None;
                        this.delete_profile_confirmed(&owned_id, cx);
                    },
                )),
            )
            .into_any_element();
        self.dialog_panel(self.tr("Delete Session"), 440.0, theme, body, buttons)
    }

    fn render_delete_group_dialog(
        &self,
        id: &str,
        name: &str,
        sessions: usize,
        scoped_commands: usize,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let consequence =
            crate::state::group_delete_consequence(self.lang(), sessions, scoped_commands);
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(12.0))
            .text_color(rgb(theme.fg))
            .child(self.tr_args(
                "Delete the group \"{name}\" and everything in it? {consequence}",
                &[("name", name), ("consequence", consequence.as_str())],
            ))
            .into_any_element();
        let owned_id = id.to_string();
        let buttons = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                ui_button(self.tr("Cancel"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.cancel_dialog(cx);
                })),
            )
            .child(
                danger_button(self.tr("Delete"), theme).clickable(cx.listener(
                    move |this, _, _, cx| {
                        this.dialog = None;
                        this.delete_group_confirmed(&owned_id, cx);
                    },
                )),
            )
            .into_any_element();
        self.dialog_panel(self.tr("Delete Group"), 440.0, theme, body, buttons)
    }

    fn render_group_name_dialog(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dialog::GroupName {
            kind,
            parent_id,
            editing_id,
            error,
        }) = self.dialog.as_ref()
        else {
            return div().into_any_element();
        };
        let kind = *kind;
        let parent_id = parent_id.clone();
        let is_rename = editing_id.is_some();
        let has_parent = parent_id.is_some();
        let error = error.clone();
        let section = self.tr(crate::state::section_label(kind));
        let groups = crate::state::group_path(&self.groups, parent_id.as_deref());
        let location = if groups.is_empty() {
            section.to_string()
        } else {
            format!(
                "{section}{}{}",
                self.tr(" / "),
                groups.join(self.tr(" / "))
            )
        };
        let title = if is_rename {
            "Rename Group"
        } else if has_parent {
            "New Subgroup"
        } else {
            "New Group"
        };
        let submit_label = if is_rename { "Rename" } else { "Create" };
        let mut body = div().flex().flex_col().gap_2();
        body = body.child(self.dialog_field_with_placeholder(
            "name",
            self.tr("Name"),
            self.tr("Group name"),
            false,
            true,
            theme,
            cx,
        ));
        body = body.child(
            div()
                .text_color(rgb(theme.fg_dim))
                .text_size(px(11.0))
                .child(self.tr_args("In {location}", &[("location", &location)])),
        );
        if let Some(error) = error {
            let error = self.error_text(&error);
            body = body.child(
                div()
                    .text_color(rgb(theme.red))
                    .text_size(px(11.0))
                    .child(error),
            );
        }
        let buttons = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_grow(1.0)
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(10.0))
                    .child({
                        let submit = self.tr(submit_label).to_lowercase();
                        self.tr_format("Enter {} · Esc {}", &[submit.as_str(), self.tr("cancel")])
                    }),
            )
            .child(
                ui_button(self.tr("Cancel"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.cancel_dialog(cx);
                })),
            )
            .child(
                accent_button(self.tr(submit_label), theme).clickable(cx.listener(
                    |this, _, window, cx| {
                        this.confirm_dialog(window, cx);
                    },
                )),
            )
            .into_any_element();
        self.dialog_panel(
            self.tr(title),
            400.0,
            theme,
            body.into_any_element(),
            buttons,
        )
    }
}
