//! Sender panel rendering: the compose row, repeat strip and the saved
//! command library, aligned with the oi-io SenderPanel.

use gpui::prelude::*;
use gpui::{AnyElement, Context, MouseButton, MouseDownEvent, div, px, rgb, rgba};

use edgeterm_core::model::SavedCommand;

use crate::state::{EdgeTermApp, FocusKind, line_ending_label, sender_color_hex};
use crate::theme::Theme;
use crate::ui::{ClickExt, icon_button, muted, next_click_id, small_button, tip};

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
                        .bg(rgb(theme.accent))
                        .child(self.ime_caret_probe()),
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
                            .bg(rgb(theme.accent))
                            .child(self.ime_caret_probe()),
                    )
                    .child(div().child(after));
            } else {
                row = row.child(div().child(line.clone()));
            }
            field = field.child(row);
        }
        field
    }

    fn sender_tag_colors(&self, command: &SavedCommand, theme: &Theme) -> (u32, u32) {
        match command.color.as_deref() {
            Some(name) => {
                let hex = sender_color_hex(theme, name);
                (mix_over(hex, 12, theme.bg_panel_alt), theme.fg)
            }
            None => (theme.bg_panel_alt, theme.fg),
        }
    }

    fn render_sender_tag(
        &self,
        command: &SavedCommand,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = command.id.clone();
        let send_id = command.id.clone();
        let menu_id = command.id.clone();
        let (tint, fg) = self.sender_tag_colors(command, &theme);
        let editing = self.sender.editing_id.as_deref() == Some(command.id.as_str());
        let tag_hex = command
            .color
            .as_deref()
            .map(|name| sender_color_hex(&theme, name));
        // The reference washes a tinted tag over the panel surface instead of
        // filling it, so every tint stays readable against its border.
        let (hover_bg, hover_border) = match tag_hex {
            Some(hex) => (mix_over(hex, 20, theme.bg_panel_alt), hex),
            None => (theme.bg_hover, theme.fg_faint),
        };
        let border = if editing {
            // gpui has no dashed borders; accent marks the tag being edited.
            theme.accent
        } else {
            match tag_hex {
                Some(hex) => mix_over(hex, 55, theme.border_strong),
                None => theme.border_strong,
            }
        };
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
            .max_w(px(360.0))
            .h(px(26.0))
            .px(px(10.0))
            .rounded_sm()
            .bg(rgb(tint))
            .border_1()
            .border_color(rgb(border))
            .text_size(px(11.0))
            .text_color(rgb(fg))
            .cursor_pointer()
            .hover(move |style| style.bg(rgb(hover_bg)).border_color(rgb(hover_border)))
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
                    .min_w(px(40.0))
                    .max_w(px(200.0))
                    .truncate()
                    .child(command.name.clone()),
            )
            .into_any_element()
    }

    fn render_sender_header(&self, side: bool, theme: Theme, cx: &mut Context<Self>) -> gpui::Div {
        let can_compact = self.sender_can_compact();
        let ending = line_ending_label(self.sender.ending);
        let target_label = self.sender_target_label();
        let mut header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px(px(12.0))
            .h(px(26.0))
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(theme.border))
            .when(side, |d| d.flex_wrap().h_auto().min_h(px(26.0)).py(px(6.0)))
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
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded_sm()
                    .text_color(rgb(theme.panel_sender))
                    .bg(wash(theme.panel_sender, 0x1F))
                    .child(
                        gpui::svg()
                            .path("ui/send.svg")
                            .size(px(13.0))
                            .text_color(rgb(theme.panel_sender)),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(self.tr("Sender")),
                    ),
            )
            .child(muted(self.tr("Ending"), theme))
            .child(
                small_button(format!("{ending} ▾"), theme)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .clickable(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                        let position = event.position();
                        this.open_sender_ending_menu(
                            f32::from(position.x) + 90.0,
                            f32::from(position.y) + 18.0,
                            cx,
                        );
                    })),
            )
            .child(muted(self.tr("Targets"), theme))
            .child(
                small_button(format!("{target_label} ▾"), theme)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .clickable(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                        let position = event.position();
                        this.open_sender_target_menu(
                            f32::from(position.x) + 90.0,
                            f32::from(position.y) + 18.0,
                            cx,
                        );
                    })),
            );
        header = header.child(div().flex_grow(1.0));
        if can_compact {
            header = header.child(
                icon_button("ui/arrow-down.svg", theme)
                    .id(next_click_id())
                    .tooltip(tip(self.tr("Collapse Sender"), theme))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .clickable(cx.listener(|this, _, _, cx| this.toggle_sender_compact(cx))),
            );
        }
        header
    }

    fn render_sender_compact(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let commands = self.sender_search_results();
        let count = commands.len();
        let target_label = self.sender_target_label();
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(24.0))
            .flex_shrink_0()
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
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .child(
                        gpui::svg()
                            .path("ui/send.svg")
                            .size(px(13.0))
                            .text_color(rgb(theme.panel_sender)),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme.fg_dim))
                            .text_size(px(11.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(self.tr("Sender")),
                    ),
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
        if commands.is_empty() {
            tags = tags.child(
                div()
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(10.0))
                    .child(self.sender_empty_message()),
            );
        }
        for command in commands.iter() {
            let id = command.id.clone();
            let send_id = command.id.clone();
            let menu_id = command.id.clone();
            let (tint, fg) = self.sender_tag_colors(command, &theme);
            let selected = self.sender.selected_id.as_deref() == Some(command.id.as_str());
            tags = tags.child(
                div()
                    .id(format!("sender-compact-tag-{id}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .px_1()
                    .py(px(1.0))
                    .rounded_sm()
                    .bg(rgb(tint))
                    .border_1()
                    .border_color(rgb(if selected { theme.accent } else { theme.border }))
                    .text_size(px(10.0))
                    .text_color(rgb(fg))
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgb(theme.bg_hover)))
                    .tooltip(tip(
                        format!(
                            "{}\n{}",
                            command.text,
                            self.sender_scope_label_for(&command.scope)
                        ),
                        theme,
                    ))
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
                        gpui::svg()
                            .path("ui/run-compact.svg")
                            .size(px(9.0))
                            .text_color(rgb(fg)),
                    )
                    .child(command.name.clone()),
            );
        }
        row = row.child(tags);
        row = row.child(
            small_button(format!("{} {count} ▾", self.tr("More")), theme)
                .id(next_click_id())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                )
                .clickable(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                    let position = event.position();
                    this.open_sender_more(f32::from(position.x), f32::from(position.y), cx);
                })),
        );
        if self.sender.sending {
            row = row.child(
                small_button(self.tr("Stop sending"), theme)
                    .id(next_click_id())
                    .tooltip(tip(self.tr("Stop after the current line"), theme))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .clickable(cx.listener(|this, _, _, cx| {
                        this.stop_sender_sending(cx);
                    })),
            );
        }
        if self.sender.schedule.is_some() {
            row = row.child(
                small_button(self.tr("Stop repeat"), theme)
                    .id(next_click_id())
                    .tooltip(tip(self.schedule_compact_title(), theme))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .clickable(cx.listener(|this, _, _, cx| {
                        this.stop_sender_schedule(cx);
                    })),
            );
        }
        row = row
            .child(
                small_button(format!("{target_label} ▾"), theme)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .clickable(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                        let position = event.position();
                        this.open_sender_target_menu(
                            f32::from(position.x) + 90.0,
                            f32::from(position.y) + 18.0,
                            cx,
                        );
                    })),
            )
            .child(
                small_button(
                    if self.sender.editing_id.is_some() {
                        self.tr("Continue editing")
                    } else {
                        self.tr("New")
                    },
                    theme,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                )
                .clickable(cx.listener(|this, _, _, cx| {
                    if this.sender_compact() {
                        this.toggle_sender_compact(cx);
                    }
                    this.focus_kind = FocusKind::SenderInput;
                    cx.notify();
                })),
            )
            .child(
                icon_button("ui/arrow-up.svg", theme)
                    .id(next_click_id())
                    .tooltip(tip(self.tr("Expand Sender"), theme))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .clickable(cx.listener(|this, _, _, cx| {
                        if this.sender_compact() {
                            this.toggle_sender_compact(cx);
                        }
                        this.focus_kind = FocusKind::SenderInput;
                        cx.notify();
                    })),
            );
        row.into_any_element()
    }

    fn sender_empty_message(&self) -> String {
        if self.sender_commands.is_empty() {
            self.tr("Save a command to add it here.").to_string()
        } else {
            self.tr(
                "No saved commands apply to this session; they are listed under the sessions, groups or kinds they were saved to.",
            )
            .to_string()
        }
    }

    fn render_sender_compose(&self, side: bool, theme: Theme, cx: &mut Context<Self>) -> gpui::Div {
        let focus = self.focus_kind.clone();
        let input_focused = focus == FocusKind::SenderInput;
        let name_focused = focus == FocusKind::SenderName;
        let ending = line_ending_label(self.sender.ending);
        let save_label = if self.sender.editing_id.is_some() {
            self.tr("Update")
        } else {
            self.tr("Save")
        };
        let placeholder = self.tr_args(
            "Type a command ({ending}); Shift+Enter adds a line",
            &[("ending", ending)],
        );
        let repeat_active = self.sender.repeat_open || self.sender.schedule.is_some();
        // The command box grows line by line up to the reference's max height.
        let mut command_box = div()
            .flex()
            .flex_grow(1.0)
            .min_w(px(160.0))
            .min_h(px(28.0))
            .max_h(px(116.0))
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
                &placeholder,
                28.0,
                true,
            ));
        // The clear × overlays the box's trailing edge, like the baseline.
        if !self.sender.input.value.is_empty() {
            command_box = command_box.child(
                icon_button("ui/close.svg", theme)
                    .id(next_click_id())
                    .absolute()
                    .right(px(6.0))
                    .top(px(3.0))
                    .tooltip(tip(self.tr("Clear"), theme))
                    .clickable(cx.listener(|this, _, _, cx| this.sender_clear(cx))),
            );
        }
        let (run_tint, run_border, run_bg, run_hover) = if self.sender.sending {
            (
                theme.red,
                wash(theme.red, 0x6B),
                wash(theme.red, 0x17),
                wash(theme.red, 0x2B),
            )
        } else {
            (
                theme.green,
                wash(theme.green, 0x6B),
                wash(theme.green, 0x17),
                wash(theme.green, 0x2B),
            )
        };
        let send_path = if self.sender.sending {
            "ui/debug-stop.svg"
        } else {
            "ui/run-compact.svg"
        };
        let send_tip = if self.sender.sending {
            self.tr("Stop after the current line").to_string()
        } else {
            self.tr("Run command (Enter)").to_string()
        };
        let send_button = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size(px(24.0))
            .rounded_sm()
            .border_1()
            .border_color(run_border)
            .bg(run_bg)
            .cursor_pointer()
            .hover(move |style| style.bg(run_hover))
            .id(next_click_id())
            .tooltip(tip(send_tip, theme))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(
                gpui::svg()
                    .path(send_path)
                    .size(px(13.0))
                    .text_color(rgb(run_tint)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.sender.sending {
                        this.stop_sender_sending(cx);
                    } else {
                        this.send_sender_text(cx);
                    }
                }),
            );
        let repeat_tip = if self.sender.schedule.is_some() {
            self.tr("A command is repeating on a timer")
        } else {
            self.tr("Repeat on a timer")
        };
        let running = self.sender.schedule.is_some();
        let mut repeat_button = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size(px(24.0))
            .rounded_sm()
            .cursor_pointer()
            .id(next_click_id())
            .tooltip(tip(repeat_tip, theme))
            .child(
                gpui::svg()
                    .path("ui/watch.svg")
                    .size(px(13.0))
                    .text_color(rgb(if running {
                        theme.green
                    } else if repeat_active {
                        theme.accent
                    } else {
                        theme.fg_faint
                    })),
            );
        if running {
            repeat_button = repeat_button
                .border_1()
                .border_color(wash(theme.green, 0x6B))
                .bg(wash(theme.green, 0x17));
        } else if repeat_active {
            repeat_button = repeat_button
                .border_1()
                .border_color(wash(theme.accent, 0x6B))
                .bg(wash(theme.accent, 0x17));
        } else {
            repeat_button = repeat_button
                .hover(|style| style.bg(rgb(theme.bg_hover)).text_color(rgb(theme.fg)));
        }
        repeat_button = repeat_button.clickable(cx.listener(|this, _, _, cx| {
            this.toggle_sender_repeat(cx);
        }));
        let mut tools = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(command_box)
            .child(send_button)
            .child(repeat_button);
        // The divider only makes sense across a wide bottom dock.
        if !side {
            tools = tools.child(
                div()
                    .flex_shrink_0()
                    .w(px(1.0))
                    .h(px(18.0))
                    .mx(px(2.0))
                    .bg(rgb(theme.border_strong)),
            );
        }
        tools = tools
            .child(
                div()
                    .flex_shrink(1.0)
                    .w(px(170.0))
                    .min_w(px(90.0))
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
                        self.tr("Tag name (optional)"),
                        28.0,
                        false,
                    )),
            )
            .child(
                sender_action_button(save_label, theme)
                    .id(next_click_id())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .clickable(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                        let position = event.position();
                        let anchor = (f32::from(position.x) + 40.0, f32::from(position.y) + 16.0);
                        this.sender.save_anchor = anchor;
                        this.open_sender_save_menu(anchor.0, anchor.1, cx);
                    })),
            );
        if self.sender.editing_id.is_some() {
            tools = tools.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(28.0))
                    .px(px(12.0))
                    .rounded_sm()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .cursor_pointer()
                    .hover(|style| style.text_color(rgb(theme.fg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .clickable(cx.listener(|this, _, _, cx| this.cancel_sender_edit(cx)))
                    .child(self.tr("Cancel")),
            );
        }
        if side {
            tools = tools.flex_wrap();
        }
        let mut compose = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .px(px(10.0))
            .py(px(9.0))
            .bg(wash(theme.bg_panel_alt, 0x6B))
            .child(tools);
        if let Some(error) = &self.sender.error {
            compose = compose.child(
                div()
                    .text_color(rgb(theme.red))
                    .text_size(px(10.0))
                    .truncate()
                    .child(self.error_text(error)),
            );
        }
        compose
    }

    fn render_sender_repeat_strip(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::Div {
        let every_focused = self.focus_kind == FocusKind::SenderEvery;
        let times_focused = self.focus_kind == FocusKind::SenderTimes;
        let running = self.sender.schedule.is_some();
        let mut strip = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(12.0))
            .px(px(10.0))
            .py(px(6.0))
            .flex_shrink_0()
            .border_t_1()
            .border_color(rgb(theme.border))
            .bg(wash(theme.bg_panel_alt, 0x6B))
            .child(
                gpui::svg()
                    .path("ui/watch.svg")
                    .size(px(12.0))
                    .flex_shrink_0()
                    .text_color(rgb(if running { theme.green } else { theme.fg_faint })),
            );
        if running {
            strip = strip
                .child(
                    div()
                        .flex_grow(1.0)
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(11.0))
                        .text_color(rgb(theme.fg_dim))
                        .child(self.schedule_status().unwrap_or_default()),
                )
                .child(
                    sender_strip_button(self.tr("Stop"), theme)
                        .id(next_click_id())
                        .clickable(cx.listener(|this, _, _, cx| this.stop_sender_schedule(cx))),
                );
            return strip;
        }
        let text_empty = self.sender.input.value.is_empty();
        strip
            .child(muted(self.tr("Every"), theme))
            .child(
                div()
                    .w(px(64.0))
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.focus_kind = FocusKind::SenderEvery;
                            cx.notify();
                        }),
                    )
                    .child(self.render_text_field(
                        &self.sender.repeat_every.value,
                        self.sender.repeat_every.cursor,
                        every_focused,
                        theme,
                        "60",
                        24.0,
                        false,
                    )),
            )
            .child(muted("s", theme))
            .child(muted(self.tr("Times"), theme))
            .child(
                div()
                    .w(px(64.0))
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.focus_kind = FocusKind::SenderTimes;
                            cx.notify();
                        }),
                    )
                    .child(self.render_text_field(
                        &self.sender.repeat_times.value,
                        self.sender.repeat_times.cursor,
                        times_focused,
                        theme,
                        "0",
                        24.0,
                        false,
                    )),
            )
            .child(muted(self.tr("0 = until stopped"), theme))
            .child(
                div()
                    .flex_grow(1.0)
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(rgb(theme.fg_faint))
                    .child(self.tr(
                        "Sends the command to the chosen targets on a timer, e.g. to keep a session alive.",
                    )),
            )
            .child(
                sender_strip_button(self.tr("Start"), theme)
                    .when(text_empty, |d| d.opacity(0.4))
                    .id(next_click_id())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .clickable(cx.listener(|this, _, _, cx| this.start_sender_repeat(cx))),
            )
    }

    fn render_sender_library(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::Div {
        let commands: Vec<SavedCommand> = self.visible_sender_commands();
        let total = self.sender_search_results().len();
        let pages = self.sender_page_count();
        let page = self.sender.page + 1;
        let mut library = div()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .min_h(px(0.0))
            .border_t_1()
            .border_color(rgb(theme.border))
            .px(px(10.0))
            .pb(px(10.0));
        if pages > 1 {
            let can_prev = self.sender.page > 0;
            let can_next = self.sender.page + 1 < pages;
            let page_button = |enabled: bool| {
                // Always stateful so enabled/disabled branches share a type.
                let button = div()
                    .id(next_click_id())
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(22.0))
                    .h(px(20.0))
                    .rounded_sm()
                    .text_color(rgb(theme.fg_dim));
                if enabled {
                    button
                        .cursor_pointer()
                        .hover(move |style| style.bg(rgb(theme.bg_hover)).text_color(rgb(theme.fg)))
                } else {
                    button.opacity(0.35)
                }
            };
            let mut head = div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .h(px(26.0))
                .child(muted(
                    self.tr_args("{count} saved commands", &[("count", &total.to_string())]),
                    theme,
                ))
                .child(div().flex_grow(1.0));
            let mut prev =
                page_button(can_prev).child(gpui::svg().path("ui/chevron-left.svg").size(px(12.0)));
            if can_prev {
                prev = prev.clickable(cx.listener(|this, _, _, cx| this.sender_prev_page(cx)));
            }
            let mut next = page_button(can_next)
                .child(gpui::svg().path("ui/chevron-right.svg").size(px(12.0)));
            if can_next {
                next = next.clickable(cx.listener(|this, _, _, cx| this.sender_next_page(cx)));
            }
            head = head
                .child(prev)
                .child(
                    div()
                        .px(px(6.0))
                        .text_color(rgb(theme.fg_dim))
                        .text_size(px(11.0))
                        .child(format!("{page} / {pages}")),
                )
                .child(next);
            library = library.child(head);
        }
        let mut tags = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(7.0))
            .content_start()
            .pt(px(if pages > 1 { 0.0 } else { 8.0 }));
        for command in &commands {
            tags = tags.child(self.render_sender_tag(command, theme, cx));
        }
        if commands.is_empty() {
            tags = tags.child(
                div()
                    .py(px(10.0))
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(11.0))
                    .child(self.sender_empty_message()),
            );
        }
        library.child(
            div()
                .id("sender-tags")
                .flex_grow(1.0)
                .min_h(px(0.0))
                .overflow_y_scroll()
                .child(tags),
        )
    }

    pub fn render_sender_panel(
        &self,
        side: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.sender_compact() {
            return self.render_sender_compact(theme, cx);
        }
        let repeat_visible = self.sender.repeat_open || self.sender.schedule.is_some();
        let mut body = div()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .min_h(px(0.0))
            .child(self.render_sender_compose(side, theme, cx));
        if repeat_visible {
            body = body.child(self.render_sender_repeat_strip(theme, cx));
        }
        body = body.child(self.render_sender_library(theme, cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.surface(theme.bg_panel, self.background_image_path.is_some()))
            .child(self.render_sender_header(side, theme, cx))
            .child(body)
            .into_any_element()
    }

    pub fn render_sender_more_popup(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let commands = self.sender_search_results();
        let total = commands.len();
        let (anchor_x, anchor_y) = self.sender.more_anchor;
        let width = 320.0;
        let max_height = 300.0;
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
            .max_h(px(220.0))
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
        for command in commands.iter().take(100) {
            let send_id = command.id.clone();
            let (tint, fg) = self.sender_tag_colors(command, &theme);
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
                        gpui::svg()
                            .path("ui/run-compact.svg")
                            .size(px(10.0))
                            .text_color(rgb(theme.fg_dim)),
                    )
                    .child(
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(rgb(tint))
                            .text_color(rgb(fg))
                            .child(command.name.clone()),
                    )
                    .child(div().flex_grow(1.0))
                    .child(
                        div()
                            .text_color(rgb(theme.fg_faint))
                            .text_size(px(10.0))
                            .truncate()
                            .child(self.sender_scope_label_for(&command.scope)),
                    ),
            );
        }
        let search_field = self.render_text_field(
            &self.sender.search.value,
            self.sender.search.cursor,
            search_focused,
            theme,
            self.tr("Find a saved command"),
            22.0,
            false,
        );
        let mut popup = div()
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
            .bg(rgb(theme.menu_bg))
            .border_1()
            .border_color(rgb(theme.menu_border))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        gpui::svg()
                            .path("ui/search.svg")
                            .size(px(12.0))
                            .text_color(rgb(theme.fg_faint)),
                    )
                    .child(
                        div()
                            .flex_grow(1.0)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.focus_kind = FocusKind::SenderSearch;
                                    cx.notify();
                                }),
                            )
                            .child(search_field),
                    ),
            )
            .child(list);
        if total > 100 {
            popup = popup.child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(px(10.0))
                    .text_color(rgb(theme.fg_faint))
                    .child(self.tr_args(
                        "Showing 100 of {count}; type to narrow",
                        &[("count", &total.to_string())],
                    )),
            );
        }
        popup.into_any_element()
    }
}

/// `color-mix(in srgb, color X%, transparent)` as a gpui rgba color.
fn wash(color: u32, alpha: u32) -> gpui::Rgba {
    rgba((color << 8) | alpha)
}

/// `color-mix(in srgb, top X%, base)` over an opaque base color.
fn mix_over(top: u32, percent: u32, base: u32) -> u32 {
    let channel = |shift: u32| {
        let t = (top >> shift) & 0xFF;
        let b = (base >> shift) & 0xFF;
        ((t * percent + b * (100 - percent)) / 100) & 0xFF
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

/// A labelled action button matching the reference's `.sender-save-btn`.
fn sender_action_button(label: impl Into<String>, theme: Theme) -> gpui::Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .h(px(28.0))
        .min_w(px(56.0))
        .px(px(12.0))
        .rounded_sm()
        .border_1()
        .border_color(rgb(theme.border_strong))
        .bg(rgb(theme.bg_panel_alt))
        .text_color(rgb(theme.fg))
        .text_size(px(11.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(move |style| {
            style
                .bg(rgb(theme.bg_hover))
                .border_color(rgb(theme.fg_faint))
        })
        .child(label.into())
}

/// The 24px variant used inside the repeat strip.
fn sender_strip_button(label: impl Into<String>, theme: Theme) -> gpui::Div {
    sender_action_button(label, theme)
        .h(px(24.0))
        .min_w(px(52.0))
        .px(px(10.0))
}
