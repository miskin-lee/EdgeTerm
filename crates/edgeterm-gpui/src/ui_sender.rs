//! Sender panel rendering: the editor, target/ending controls and the saved
//! command tag library.

use gpui::prelude::*;
use gpui::{AnyElement, Context, MouseButton, MouseDownEvent, div, px, rgb};

use edgeterm_core::model::SavedCommand;

use crate::panel_dock::PanelName;
use crate::state::{EdgeTermApp, FocusKind, line_ending_label, sender_color_hex};
use crate::theme::Theme;
use crate::ui::{ClickExt, muted, small_button, tip};

impl EdgeTermApp {
    pub(crate) fn render_text_field(
        &self,
        value: &str,
        cursor: usize,
        focused: bool,
        theme: Theme,
        placeholder: &str,
        height: f32,
        multiline: bool,
    ) -> gpui::Div {
        let mut field = div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .px_2()
            .py_1()
            .overflow_hidden()
            .rounded_sm()
            .bg(rgb(theme.bg_field))
            .border_1()
            .border_color(rgb(if focused { theme.accent } else { theme.border }))
            .text_color(rgb(theme.fg))
            .text_size(px(12.0))
            .whitespace_nowrap();
        // Single-line fields grow to fit their text and padding instead of
        // clipping it; multi-line fields fill the wrapper they are given.
        field = if multiline {
            field.h_full()
        } else {
            field.min_h(px(height))
        };
        if value.is_empty() && !(focused && !self.ime_marked.is_empty()) {
            let mut row = div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(16.0))
                .text_color(rgb(theme.fg_faint));
            if focused {
                row = row.child(
                    div()
                        .flex_shrink_0()
                        .w(px(1.0))
                        .h(px(14.0))
                        .bg(rgb(theme.accent)),
                );
            }
            row = row.child(placeholder.to_string());
            return field.child(row);
        }
        let chars: Vec<char> = value.chars().collect();
        let cursor = cursor.min(chars.len());
        let segments: Vec<String> = if multiline {
            let mut lines = Vec::new();
            let mut current = String::new();
            for ch in &chars {
                if *ch == '\n' {
                    lines.push(current.clone());
                    current.clear();
                } else {
                    current.push(*ch);
                }
            }
            lines.push(current);
            lines
        } else {
            vec![value.to_string()]
        };
        let mut cursor_line = 0;
        let mut cursor_col = 0;
        {
            let mut seen = 0;
            for (index, line) in segments.iter().enumerate() {
                let len = line.chars().count();
                if cursor <= seen + len {
                    cursor_line = index;
                    cursor_col = cursor - seen;
                    break;
                }
                seen += len + 1;
            }
        }
        for (index, line) in segments.iter().enumerate() {
            let mut row = div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(16.0))
                .flex_shrink_0();
            if focused && index == cursor_line {
                let (before, preedit, after) =
                    self.field_parts(line, cursor_col.min(line.chars().count()), true);
                row = row.child(div().child(before));
                if !preedit.is_empty() {
                    row = row.child(
                        div()
                            .text_color(rgb(theme.accent))
                            .underline()
                            .child(preedit),
                    );
                }
                row = row
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(1.0))
                            .h(px(14.0))
                            .bg(rgb(theme.accent)),
                    )
                    .child(div().child(after));
            } else {
                row = row.child(div().child(line.clone()));
            }
            field = field.child(row);
        }
        field
    }

    fn render_sender_tag(
        &self,
        command: &SavedCommand,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = command.id.clone();
        let send_id = command.id.clone();
        let edit_id = command.id.clone();
        let delete_id = command.id.clone();
        let menu_id = command.id.clone();
        let tint = command
            .color
            .as_deref()
            .map(|name| sender_color_hex(&theme, name))
            .unwrap_or(theme.bg_field);
        let fg = if command.color.is_some() {
            theme.accent_contrast
        } else {
            theme.fg
        };
        let editing = self.sender.editing_id.as_deref() == Some(command.id.as_str());
        let tip_text = format!(
            "{}\n{}",
            command.text,
            self.sender_scope_label_for(&command.scope)
        );
        div()
            .id(format!("sender-tag-{id}"))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_1()
            .py(px(1.0))
            .rounded_sm()
            .bg(rgb(if editing {
                theme.bg_active
            } else {
                theme.bg_panel
            }))
            .border_1()
            .border_color(rgb(theme.border))
            .text_size(px(11.0))
            .text_color(rgb(fg))
            .cursor_pointer()
            .hover(move |style| style.bg(rgb(theme.bg_hover)))
            .tooltip(tip(tip_text, theme))
            .clickable(cx.listener(move |this, _, _, cx| {
                this.send_saved_command(&send_id, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.sender_context_menu(
                        &menu_id,
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                }),
            )
            .child(
                div()
                    .px_1()
                    .rounded_sm()
                    .bg(rgb(tint))
                    .text_color(rgb(if command.color.is_some() {
                        theme.accent_contrast
                    } else {
                        theme.fg_dim
                    }))
                    .child(command.name.clone()),
            )
            .child(
                div()
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(9.0))
                    .child(line_ending_label(command.ending)),
            )
            .child(
                small_button("✎", theme).clickable(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.edit_saved_command(&edit_id, cx);
                })),
            )
            .child(
                small_button("×", theme).clickable(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.delete_saved_command(&delete_id, cx);
                })),
            )
            .into_any_element()
    }

    fn render_sender_header(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::Div {
        let can_compact = self.sender_can_compact();
        let compact = self.sender_compact();
        let mut header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(22.0))
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(theme.border))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.begin_panel_drag(
                        crate::panel_dock::PanelName::Sender,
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
                        crate::panel_dock::PanelName::Sender,
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                }),
            )
            .child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.tr("Sender")),
            )
            .child(muted(
                self.tr_args(
                    "{count} connected",
                    &[(
                        "count",
                        &self
                            .sessions
                            .values()
                            .filter(|s| s.state == crate::state::ConnState::Connected)
                            .count()
                            .to_string(),
                    )],
                ),
                theme,
            ))
            .child(div().flex_grow(1.0));
        if can_compact {
            header = header.child(
                small_button(if compact { "▴" } else { "▾" }, theme)
                    .clickable(cx.listener(|this, _, _, cx| this.toggle_sender_compact(cx))),
            );
        }
        header
    }

    fn render_sender_compact(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let commands: Vec<SavedCommand> = self.visible_sender_commands();
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .size_full()
            .bg(rgb(theme.bg_panel))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.begin_panel_drag(
                        crate::panel_dock::PanelName::Sender,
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
                        crate::panel_dock::PanelName::Sender,
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.tr("Sender")),
            );
        let mut tags = div()
            .id("sender-compact-tags")
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .overflow_x_scroll();
        for command in commands.iter() {
            let id = command.id.clone();
            let send_id = command.id.clone();
            let menu_id = command.id.clone();
            let tint = command
                .color
                .as_deref()
                .map(|name| sender_color_hex(&theme, name))
                .unwrap_or(theme.bg_field);
            let fg = if command.color.is_some() {
                theme.accent_contrast
            } else {
                theme.fg
            };
            tags = tags.child(
                div()
                    .id(format!("sender-compact-tag-{id}"))
                    .flex_shrink_0()
                    .px_1()
                    .py(px(1.0))
                    .rounded_sm()
                    .bg(rgb(tint))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .text_size(px(10.0))
                    .text_color(rgb(fg))
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgb(theme.bg_hover)))
                    .clickable(cx.listener(move |this, _, _, cx| {
                        this.send_saved_command(&send_id, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.sender_context_menu(
                                &menu_id,
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                                cx,
                            );
                        }),
                    )
                    .child(command.name.clone()),
            );
        }
        row = row.child(tags);
        let target = if self.sender.target_all {
            self.tr("All sessions")
        } else {
            self.tr("Current session")
        };
        row = row.child(
            small_button(target, theme).clickable(cx.listener(|this, _, _, cx| {
                this.toggle_sender_target(cx);
            })),
        );
        if self.sender.sending {
            row = row.child(
                small_button(self.tr("Stop sending"), theme).clickable(cx.listener(
                    |this, _, _, cx| {
                        this.stop_sender_sending(cx);
                    },
                )),
            );
        }
        if self.sender.schedule.is_some() {
            row = row.child(
                small_button(self.tr("Stop repeat"), theme).clickable(cx.listener(
                    |this, _, _, cx| {
                        this.stop_sender_schedule(cx);
                    },
                )),
            );
        }
        row = row
            .child(
                small_button(self.tr("More"), theme)
                    .id(crate::ui::next_click_id())
                    .clickable(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                        let position = event.position();
                        this.open_sender_more(f32::from(position.x), f32::from(position.y), cx);
                    })),
            )
            .child(
                small_button("▴", theme).clickable(cx.listener(|this, _, _, cx| {
                    this.toggle_sender_compact(cx);
                })),
            );
        row.into_any_element()
    }

    pub fn render_sender_panel(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.sender_compact() {
            return self.render_sender_compact(theme, cx);
        }
        let focus = self.focus_kind.clone();
        let input_focused = focus == FocusKind::SenderInput;
        let name_focused = focus == FocusKind::SenderName;
        let search_focused = focus == FocusKind::SenderSearch;
        let ending = line_ending_label(self.sender.ending);
        let save_label = if self.sender.editing_id.is_some() {
            self.tr("Update")
        } else {
            self.tr("Save")
        };
        let commands: Vec<SavedCommand> = self.visible_sender_commands();
        let pages = self.sender_page_count();
        let page = self.sender.page + 1;
        let target_label = self.sender_target_label();
        let mut tags = div().flex().flex_row().flex_wrap().gap_1().content_start();
        for command in &commands {
            tags = tags.child(self.render_sender_tag(command, theme, cx));
        }
        if commands.is_empty() {
            tags = tags.child(
                div()
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(11.0))
                    .child(self.tr("No saved commands in this scope")),
            );
        }
        let mut tag_col =
            div()
                .flex_grow(1.0)
                .min_w(px(0.0))
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_grow(1.0)
                                .text_color(rgb(theme.fg_dim))
                                .text_size(px(10.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(self.tr("Saved commands")),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .w(px(110.0))
                                        .cursor_text()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                // Close the More popup here so the
                                                // root click handler keeps the
                                                // search field focused.
                                                this.sender.more_open = false;
                                                this.sender.page = 0;
                                                this.focus_kind = FocusKind::SenderSearch;
                                                cx.notify();
                                            }),
                                        )
                                        .child(self.render_text_field(
                                            &self.sender.search.value,
                                            self.sender.search.cursor,
                                            search_focused,
                                            theme,
                                            "Search",
                                            20.0,
                                            false,
                                        )),
                                )
                                .child(small_button("◀", theme).clickable(
                                    cx.listener(|this, _, _, cx| this.sender_prev_page(cx)),
                                ))
                                .child(
                                    div()
                                        .text_color(rgb(theme.fg_faint))
                                        .text_size(px(10.0))
                                        .child(format!("{page}/{pages}")),
                                )
                                .child(small_button("▶", theme).clickable(
                                    cx.listener(|this, _, _, cx| this.sender_next_page(cx)),
                                )),
                        ),
                )
                .child(
                    div()
                        .id("sender-tags")
                        .flex_grow(1.0)
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .child(tags),
                );
        if self.sender.schedule.is_some() {
            let stop = small_button(self.tr("Stop repeat"), theme);
            tag_col = tag_col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(muted(self.schedule_status().unwrap_or_default(), theme))
                    .child(stop.clickable(cx.listener(|this, _, _, cx| {
                        this.stop_sender_schedule(cx);
                    }))),
            );
        }
        let dock = self.settings.panel_docks.dock_of(PanelName::Sender);
        let panel_width = self
            .dock_slot_bounds
            .lock()
            .get(&(dock, PanelName::Sender))
            .map(|bounds| f32::from(bounds.size.width))
            .unwrap_or(self.window_size.0);
        let stacked = dock.is_side() || panel_width < 560.0;
        let editor_width = (!stacked).then(|| (panel_width - 220.0).clamp(280.0, 430.0));
        let mut editor = div().flex().flex_col().gap_1();
        editor = match editor_width {
            Some(width) => editor
                .w(px(width))
                .flex_shrink_0()
                .pr_2()
                .border_r_1()
                .border_color(rgb(theme.border)),
            None => editor
                .w_full()
                .flex_shrink_0()
                .pb_1()
                .border_b_1()
                .border_color(rgb(theme.border)),
        };
        editor = editor
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_grow(1.0)
                            .min_w(px(0.0))
                            .max_w(px(150.0))
                            .cursor_text()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.focus_kind = FocusKind::SenderName;
                                    cx.notify();
                                }),
                            )
                            .child(self.render_text_field(
                                &self.sender.name.value,
                                self.sender.name.cursor,
                                name_focused,
                                theme,
                                self.tr("Command name"),
                                22.0,
                                false,
                            )),
                    )
                    .child(small_button(save_label, theme).clickable(cx.listener(
                        |this, event: &gpui::ClickEvent, _, cx| {
                            let position = event.position();
                            this.open_sender_save_menu(
                                f32::from(position.x) - 160.0,
                                f32::from(position.y) + 4.0,
                                cx,
                            );
                        },
                    )))
                    .child(
                        small_button(self.tr("Send"), theme)
                            .clickable(cx.listener(|this, _, _, cx| this.send_sender_text(cx))),
                    ),
            )
            .child(
                div()
                    .flex_grow(1.0)
                    .min_h(px(64.0))
                    .overflow_hidden()
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.focus_kind = FocusKind::SenderInput;
                            cx.notify();
                        }),
                    )
                    .child(self.render_text_field(
                        &self.sender.input.value,
                        self.sender.input.cursor,
                        input_focused,
                        theme,
                        self.tr("Type a command, then Enter to send (Ctrl+Enter for a newline)…"),
                        64.0,
                        true,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        small_button(
                            self.tr_args("Target: {target}", &[("target", &target_label)]),
                            theme,
                        )
                        .clickable(cx.listener(|this, _, _, cx| {
                            this.toggle_sender_target(cx);
                        })),
                    )
                    .child(
                        small_button(
                            self.tr_args("Ending: {ending}", &[("ending", ending)]),
                            theme,
                        )
                        .clickable(cx.listener(|this, _, _, cx| {
                            this.cycle_sender_ending(cx);
                        })),
                    )
                    .child(div().flex_grow(1.0))
                    .child(small_button(self.tr("Repeat"), theme).clickable(
                        cx.listener(|this, _, _, cx| this.open_sender_repeat_dialog(cx)),
                    ))
                    .child(
                        small_button(self.tr("Clear"), theme)
                            .clickable(cx.listener(|this, _, _, cx| this.sender_clear(cx))),
                    )
                    .when(self.sender.editing_id.is_some(), |row| {
                        row.child(
                            small_button(self.tr("Cancel"), theme).clickable(
                                cx.listener(|this, _, _, cx| this.cancel_sender_edit(cx)),
                            ),
                        )
                    })
                    .child(small_button(save_label, theme).clickable(cx.listener(
                        |this, event: &gpui::ClickEvent, _, cx| {
                            let position = event.position();
                            this.open_sender_save_menu(
                                f32::from(position.x) - 160.0,
                                f32::from(position.y) - 220.0,
                                cx,
                            );
                        },
                    )))
                    .when(self.sender.sending, |row| {
                        row.child(
                            small_button(self.tr("Stop sending"), theme).clickable(
                                cx.listener(|this, _, _, cx| this.stop_sender_sending(cx)),
                            ),
                        )
                    }),
            );
        if let Some(error) = &self.sender.error {
            editor = editor.child(
                div()
                    .text_color(rgb(theme.red))
                    .text_size(px(10.0))
                    .truncate()
                    .child(self.error_text(error)),
            );
        }
        let mut body = div()
            .flex()
            .flex_grow(1.0)
            .min_h(px(0.0))
            .p_1()
            .gap_1()
            .child(editor)
            .child(tag_col);
        body = if stacked {
            body.flex_col()
        } else {
            body.flex_row()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.surface(theme.bg_panel, self.background_image_path.is_some()))
            .child(self.render_sender_header(theme, cx))
            .child(body)
            .into_any_element()
    }

    pub fn render_sender_more_popup(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let commands = self.sender_search_results();
        let (anchor_x, anchor_y) = self.sender.more_anchor;
        let width = 240.0;
        let max_height = 240.0;
        let max_left = (self.window_size.0 - width - 4.0).max(4.0);
        let left = (anchor_x - width).clamp(4.0, max_left);
        let top = if anchor_y > max_height + 16.0 {
            (anchor_y - max_height - 4.0).max(4.0)
        } else {
            (anchor_y + 4.0).min((self.window_size.1 - max_height - 4.0).max(4.0))
        };
        let search_focused = self.focus_kind == FocusKind::SenderSearch;
        let mut list = div()
            .id("sender-more-list")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .max_h(px(180.0))
            .overflow_y_scroll();
        if commands.is_empty() {
            list = list.child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(px(11.0))
                    .text_color(rgb(theme.fg_faint))
                    .child(self.tr("No matching commands")),
            );
        }
        for command in commands.into_iter().take(100) {
            let send_id = command.id.clone();
            let tint = command
                .color
                .as_deref()
                .map(|name| sender_color_hex(&theme, name))
                .unwrap_or(theme.bg_field);
            let fg = if command.color.is_some() {
                theme.accent_contrast
            } else {
                theme.fg
            };
            list = list.child(
                div()
                    .id(format!("sender-more-{}", command.id))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .text_size(px(11.0))
                    .text_color(rgb(theme.fg))
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgb(theme.bg_hover)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.send_saved_command(&send_id, cx);
                        }),
                    )
                    .child(
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(rgb(tint))
                            .text_color(rgb(fg))
                            .child(command.name.clone()),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme.fg_faint))
                            .text_size(px(9.0))
                            .child(line_ending_label(command.ending)),
                    ),
            );
        }
        let search_field = self.render_text_field(
            &self.sender.search.value,
            self.sender.search.cursor,
            search_focused,
            theme,
            self.tr("Search commands"),
            22.0,
            false,
        );
        div()
            .id("sender-more-popup")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_md()
            .bg(rgb(theme.bg_panel))
            .border_1()
            .border_color(rgb(theme.border))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(
                div()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.focus_kind = FocusKind::SenderSearch;
                            cx.notify();
                        }),
                    )
                    .child(search_field),
            )
            .child(list)
            .into_any_element()
    }
}
