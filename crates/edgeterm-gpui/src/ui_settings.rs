//! Settings, shortcut editor, about/message boxes and the SSH config import
//! chooser.

use gpui::prelude::*;
use gpui::{AnyElement, Context, MouseButton, canvas, div, px, rgb};

use crate::dialogs::next_theme;
use crate::shortcuts::COMMANDS;
use crate::state::{Dialog, DisplayField, DisplaySettingsDraft, EdgeTermApp, FocusKind};
use crate::theme::Theme;
use crate::ui::{ClickExt, accent_button, muted, small_button, ui_button};
use crate::ui_dialogs::{modal_button, modal_primary_button};

impl EdgeTermApp {
    fn settings_toggle(
        &self,
        key: &str,
        label: &str,
        value: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key_owned = key.to_string();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .py(px(2.0))
            .cursor_pointer()
            .clickable(cx.listener(move |this, _, _, cx| {
                this.toggle_setting(&key_owned, cx);
            }))
            .child(
                div()
                    .size(px(15.0))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.border_strong))
                    .bg(rgb(if value { theme.accent } else { theme.bg_field }))
                    .text_color(rgb(theme.accent_contrast))
                    .text_size(px(11.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if value { "✓" } else { "" }),
            )
            .child(
                div()
                    .text_color(rgb(theme.fg))
                    .text_size(px(12.0))
                    .child(self.tr(label).to_string()),
            )
            .into_any_element()
    }

    fn settings_stepper(
        &self,
        label: &str,
        value: String,
        theme: Theme,
        cx: &mut Context<Self>,
        down: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        up: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .py(px(2.0))
            .child(
                div()
                    .w(px(160.0))
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(self.tr(label).to_string()),
            )
            .child(
                small_button("−", theme).clickable(cx.listener(move |this, _, _, cx| {
                    down(this, cx);
                })),
            )
            .child(
                div()
                    .min_w(px(90.0))
                    .text_color(rgb(theme.fg))
                    .text_size(px(11.0))
                    .child(value),
            )
            .child(
                small_button("＋", theme).clickable(cx.listener(move |this, _, _, cx| {
                    up(this, cx);
                })),
            )
            .into_any_element()
    }

    pub fn render_settings_dialog(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut body = div().flex().flex_col().gap_2().text_size(px(12.0));
        // Appearance.
        body = body.child(muted(self.tr("Appearance"), theme));
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(160.0))
                        .text_color(rgb(theme.fg_dim))
                        .text_size(px(11.0))
                        .child(self.tr("Theme")),
                )
                .child(
                    small_button(self.settings.theme.label(), theme)
                        .clickable(cx.listener(|this, _, _, cx| this.cycle_theme(cx))),
                )
                .child(muted(
                    self.tr_args(
                        "next: {theme}",
                        &[("theme", next_theme(self.settings.theme).label())],
                    ),
                    theme,
                )),
        );
        body = body.child(self.settings_stepper(
            "Font size",
            format!("{:.1} px", self.settings.font_size),
            theme,
            cx,
            |this, cx| this.adjust_font_size(-1.0, cx),
            |this, cx| this.adjust_font_size(1.0, cx),
        ));
        body = body.child(self.settings_stepper(
            "Line height",
            format!("{:.2}×", self.settings.line_height),
            theme,
            cx,
            |this, cx| this.adjust_line_height(-0.05, cx),
            |this, cx| this.adjust_line_height(0.05, cx),
        ));
        body = body.child(self.settings_stepper(
            "Scrollback",
            self.tr_args(
                "{count} lines",
                &[("count", &self.settings.terminal_scrollback.to_string())],
            ),
            theme,
            cx,
            |this, cx| this.adjust_scrollback(-5_000, cx),
            |this, cx| this.adjust_scrollback(5_000, cx),
        ));
        let mut language_row = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(
                div()
                    .w(px(160.0))
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(self.tr("UI Language")),
            );
        for language in crate::i18n::available_languages() {
            let selected = self.settings.ui_language() == language.code;
            let button = if selected {
                accent_button(language.label, theme)
            } else {
                small_button(language.label, theme)
            };
            let code = language.code;
            language_row =
                language_row.child(button.clickable(cx.listener(move |this, _, _, cx| {
                    this.set_language(code, cx);
                })));
        }
        body = body.child(language_row);
        let i18n_dir =
            crate::i18n::config_dir(self.settings.i18n_dir.as_deref().map(std::path::Path::new));
        body =
            body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(160.0))
                            .text_color(rgb(theme.fg_dim))
                            .text_size(px(11.0))
                            .child(self.tr("i18n Directory")),
                    )
                    .child(
                        div()
                            .min_w(px(0.0))
                            .flex_grow(1.0)
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(rgb(theme.fg_faint))
                            .child(i18n_dir.display().to_string()),
                    )
                    .child(small_button(self.tr("Reload Languages"), theme).clickable(
                        cx.listener(|this, _, _, cx| {
                            this.reload_i18n(cx);
                        }),
                    )),
            );

        // Terminal behaviour.
        body = body.child(muted(self.tr("Terminal"), theme));
        let mut toggles = div().flex().flex_row().flex_wrap().gap_4();
        for (key, label, value) in [
            (
                "cursor_blink",
                "Blinking cursor",
                self.settings.cursor_blink,
            ),
            (
                "copy_on_select",
                "Copy on select",
                self.settings.copy_on_select,
            ),
            (
                "paste_warning",
                "Warn before pasting",
                self.settings.paste_warning,
            ),
            (
                "suggestions_enabled",
                "Command suggestions",
                self.settings.suggestions_enabled,
            ),
            (
                "semantic_highlight",
                "Semantic highlighting",
                self.settings.semantic_highlight,
            ),
            (
                "show_line_numbers",
                "Line-number gutter",
                self.settings.show_line_numbers,
            ),
            (
                "show_timestamps",
                "Timestamp gutter",
                self.settings.show_timestamps,
            ),
            (
                "default_record",
                "Record sessions",
                self.settings.default_record,
            ),
        ] {
            toggles = toggles.child(self.settings_toggle(key, label, value, theme, cx));
        }
        body = body.child(toggles);
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(160.0))
                        .text_color(rgb(theme.fg_dim))
                        .text_size(px(11.0))
                        .child(self.tr("Right click")),
                )
                .child(
                    small_button(
                        if self.settings.right_click == "menu" {
                            self.tr("Show menu")
                        } else {
                            self.tr("Copy / paste")
                        },
                        theme,
                    )
                    .clickable(cx.listener(|this, _, _, cx| this.cycle_right_click(cx))),
                ),
        );
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(160.0))
                        .text_color(rgb(theme.fg_dim))
                        .text_size(px(11.0))
                        .child(self.tr("Backspace sends")),
                )
                .child(
                    small_button(
                        if self.settings.default_backspace == "controlH" {
                            "Ctrl+H (0x08)"
                        } else {
                            "DEL (0x7F)"
                        },
                        theme,
                    )
                    .clickable(cx.listener(|this, _, _, cx| this.cycle_default_backspace(cx))),
                ),
        );
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(160.0))
                        .text_color(rgb(theme.fg_dim))
                        .text_size(px(11.0))
                        .child(self.tr("Default encoding")),
                )
                .child(
                    small_button(
                        self.settings
                            .default_encoding
                            .clone()
                            .unwrap_or_else(|| self.tr("Auto (UTF-8)").to_string()),
                        theme,
                    )
                    .clickable(cx.listener(|this, _, _, cx| this.cycle_default_encoding(cx))),
                ),
        );
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(160.0))
                        .text_color(rgb(theme.fg_dim))
                        .text_size(px(11.0))
                        .child(self.tr("Default locale")),
                )
                .child(
                    small_button(
                        self.settings
                            .default_locale
                            .clone()
                            .unwrap_or_else(|| self.tr("Auto").to_string()),
                        theme,
                    )
                    .clickable(cx.listener(|this, _, _, cx| this.cycle_default_locale(cx))),
                ),
        );

        // Layout and closing.
        body = body.child(muted(self.tr("Layout"), theme));
        let mut panels = div().flex().flex_row().flex_wrap().gap_4();
        for (key, label, value) in [
            (
                "show_session_panel",
                "Session panel",
                self.settings.show_session_panel,
            ),
            (
                "show_filer_panel",
                "Filer panel",
                self.settings.show_filer_panel,
            ),
            (
                "show_sender_panel",
                "Sender panel",
                self.settings.show_sender_panel,
            ),
            (
                "confirm_close",
                "Confirm on close",
                self.settings.confirm_close,
            ),
            (
                "quit_confirm",
                "Confirm on quit",
                self.settings.quit_confirm,
            ),
        ] {
            panels = panels.child(self.settings_toggle(key, label, value, theme, cx));
        }
        body = body.child(panels);
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(muted(self.tr("Command history"), theme))
                .child(
                    small_button(self.tr("Clear..."), theme)
                        .clickable(cx.listener(|this, _, _, cx| this.request_clear_history(cx))),
                ),
        );

        let buttons = div()
            .flex()
            .flex_row()
            .gap_2()
            .child(
                ui_button(self.tr("Restore Defaults"), theme)
                    .clickable(cx.listener(|this, _, _, cx| this.request_reset_settings(cx))),
            )
            .child(div().flex_grow(1.0))
            .child(
                accent_button(self.tr("Close"), theme).clickable(cx.listener(
                    |this, _, window, cx| {
                        this.confirm_dialog(window, cx);
                    },
                )),
            )
            .into_any_element();
        self.dialog_panel("Settings", 640.0, theme, body.into_any_element(), buttons)
    }

    fn display_setting_row(
        &self,
        label: &str,
        hint: &str,
        control: AnyElement,
        theme: Theme,
        align_top: bool,
    ) -> gpui::Div {
        let mut label_col = div()
            .w(px(172.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.fg))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(self.tr(label).to_string()),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .line_height(gpui::relative(1.3))
                    .text_color(rgb(theme.fg_faint))
                    .child(self.tr(hint).to_string()),
            );
        if align_top {
            label_col = label_col.pt(px(3.0));
        }
        let row = div().flex().flex_row();
        let row = if align_top {
            row.items_start()
        } else {
            row.items_center()
        };
        row.gap_3()
            .py(px(2.0))
            .w_full()
            .child(label_col)
            .child(div().flex_1().min_w(px(0.0)).child(control))
    }

    #[allow(clippy::too_many_arguments)]
    fn display_stepper_control(
        &self,
        field: DisplayField,
        value: String,
        unit: &str,
        ratio: f32,
        theme: Theme,
        cx: &mut Context<Self>,
        dec: fn(&mut EdgeTermApp, &mut Context<Self>),
        inc: fn(&mut EdgeTermApp, &mut Context<Self>),
    ) -> AnyElement {
        let editing = self
            .display_edit
            .as_ref()
            .filter(|edit| edit.field == field);
        let bounds_map = self.display_slider_bounds.clone();
        let track = div()
            .relative()
            .flex_1()
            .min_w(px(36.0))
            .h(px(18.0))
            .flex()
            .items_center()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.begin_display_slider(field, f32::from(event.position.x), cx);
                }),
            )
            .child(
                div()
                    .w_full()
                    .h(px(4.0))
                    .rounded_full()
                    .bg(rgb(theme.border))
                    .child(
                        div()
                            .w(gpui::relative(ratio.clamp(0.02, 1.0)))
                            .h_full()
                            .rounded_full()
                            .bg(rgb(theme.accent)),
                    ),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_map.lock().insert(field, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        let mut boxed = div()
            .w(px(56.0))
            .h(px(30.0))
            .flex_shrink_0()
            .rounded_md()
            .bg(rgb(theme.bg_field))
            .border_1()
            .border_color(rgb(if editing.is_some() {
                theme.accent
            } else {
                theme.border
            }))
            .text_size(px(12.0))
            .text_color(rgb(theme.fg))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.begin_display_edit(field, cx);
                }),
            );
        boxed = match editing {
            Some(edit) => {
                let (before, preedit, after) =
                    self.field_parts(&edit.text.value, edit.text.cursor, true);
                let mut content = boxed.child(before);
                if !preedit.is_empty() {
                    content = content.child(
                        div()
                            .text_color(rgb(theme.accent))
                            .underline()
                            .child(preedit),
                    );
                }
                content
                    .child(div().w(px(1.0)).h(px(14.0)).bg(rgb(theme.accent)))
                    .child(after)
            }
            None => boxed.child(value),
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .w_full()
            .child(
                modal_button("−", theme)
                    .w(px(30.0))
                    .px_0()
                    .clickable(cx.listener(move |this, _, _, cx| dec(this, cx))),
            )
            .child(track)
            .child(boxed)
            .child(
                modal_button("+", theme)
                    .w(px(30.0))
                    .px_0()
                    .clickable(cx.listener(move |this, _, _, cx| inc(this, cx))),
            )
            .child(
                div()
                    .min_w(px(18.0))
                    .text_size(px(11.0))
                    .text_color(rgb(theme.fg_faint))
                    .child(unit.to_string()),
            )
            .into_any_element()
    }

    fn display_font_picker(
        &self,
        panel: bool,
        draft: &DisplaySettingsDraft,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = if panel {
            draft.panel_font_family.clone()
        } else {
            draft.buffer_font_family.clone()
        };
        let field = if panel {
            DisplayField::PanelFamily
        } else {
            DisplayField::BufferFamily
        };
        let editing = self
            .display_edit
            .as_ref()
            .filter(|edit| edit.field == field)
            .map(|edit| edit.text.clone());
        let open = self.display_font_menu == Some(panel) || editing.is_some();
        let typed = editing
            .as_ref()
            .map(|text| text.value.clone())
            .unwrap_or_default();
        let mut label_box = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(12.0))
            .text_color(rgb(theme.fg));
        if let Some(text) = &editing {
            let (before, preedit, after) = self.field_parts(&text.value, text.cursor, true);
            if text.value.is_empty() && preedit.is_empty() {
                label_box = label_box
                    .text_color(rgb(theme.fg_faint))
                    .child(self.tr("System default").to_string());
            } else {
                label_box = label_box.child(before);
                if !preedit.is_empty() {
                    label_box = label_box.child(
                        div()
                            .text_color(rgb(theme.accent))
                            .underline()
                            .child(preedit),
                    );
                }
                label_box = label_box
                    .child(div().w(px(1.0)).h(px(14.0)).bg(rgb(theme.accent)))
                    .child(after);
            }
        } else if current.is_empty() {
            label_box = label_box.child(self.tr("System default").to_string());
        } else {
            label_box = label_box.font_family(current.clone()).child(current.clone());
        }
        let mut picker = div().flex().flex_col().gap_1().w_full().child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .w_full()
                .h(px(30.0))
                .px_2()
                .rounded_md()
                .bg(rgb(theme.bg_field))
                .border_1()
                .border_color(rgb(if open { theme.accent } else { theme.border }))
                .cursor_pointer()
                .hover(move |s| s.border_color(rgb(theme.border_strong)))
                .clickable(cx.listener(move |this, _, _, cx| {
                    this.begin_display_edit(field, cx);
                }))
                .child(label_box)
                .child(
                    div()
                        .ml_2()
                        .flex_shrink_0()
                        .text_size(px(10.0))
                        .text_color(rgb(theme.fg_dim))
                        .child(if open { "▴" } else { "▾" }),
                ),
        );
        if open {
            let mut families: Vec<String> = Vec::new();
            families.push(String::new());
            if !current.is_empty() {
                families.push(current.clone());
            }
            let filter = typed.trim().to_lowercase();
            for family in &draft.system_fonts {
                if (filter.is_empty() || family.to_lowercase().contains(&filter))
                    && !families.contains(family)
                {
                    families.push(family.clone());
                }
                if families.len() >= 60 {
                    break;
                }
            }
            let mut list = div()
                .id("display-font-list")
                .flex()
                .flex_col()
                .gap(px(1.0))
                .max_h(px(168.0))
                .overflow_y_scroll()
                .p_1()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme.border))
                .bg(rgb(theme.bg_panel_alt));
            for family in families {
                let selected = family == current;
                let is_default = family.is_empty();
                let item_label = if is_default {
                    self.tr("System default").to_string()
                } else {
                    family.clone()
                };
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .h(px(26.0))
                        .px_2()
                        .rounded_sm()
                        .bg(rgb(if selected {
                            theme.accent_soft
                        } else {
                            theme.bg_panel_alt
                        }))
                        .text_color(rgb(theme.fg))
                        .text_size(px(11.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgb(theme.bg_hover)))
                        .clickable(cx.listener(move |this, _, _, cx| {
                            this.select_display_font_family(panel, family.clone(), cx);
                        }))
                        .child(div().flex_1().min_w(px(0.0)).truncate().child(item_label))
                        .child(if selected {
                            div().text_color(rgb(theme.accent)).child("✓")
                        } else {
                            div().child("")
                        }),
                );
            }
            picker = picker.child(list);
        }
        picker.into_any_element()
    }

    pub(crate) fn render_display_settings_dialog(
        &self,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = div().flex().flex_col().gap(px(12.0));
        if let Some(draft) = &self.display_draft {
            let panel_size = draft.panel_font_size;
            body = body.child(self.display_setting_row(
                "Panels",
                "Filer, Session, and Sender panels",
                self.display_stepper_control(
                    DisplayField::PanelFont,
                    panel_size.to_string(),
                    "px",
                    (panel_size - 8.0) / 24.0,
                    theme,
                    cx,
                    |this, cx| this.adjust_display_panel_font(-1.0, cx),
                    |this, cx| this.adjust_display_panel_font(1.0, cx),
                ),
                theme,
                false,
            ));
            body = body.child(self.display_setting_row(
                "Interface font",
                "Menus, tabs, panels and dialogs",
                self.display_font_picker(true, draft, theme, cx),
                theme,
                true,
            ));
            let buffer_size = draft.buffer_font_size;
            body = body.child(self.display_setting_row(
                "Buffer",
                "Terminal output and its gutter",
                self.display_stepper_control(
                    DisplayField::BufferFont,
                    buffer_size.to_string(),
                    "px",
                    (buffer_size - 8.0) / 24.0,
                    theme,
                    cx,
                    |this, cx| this.adjust_display_buffer_font(-1.0, cx),
                    |this, cx| this.adjust_display_buffer_font(1.0, cx),
                ),
                theme,
                false,
            ));
            body = body.child(self.display_setting_row(
                "Buffer font",
                "Terminal typeface; pick a monospaced one",
                self.display_font_picker(false, draft, theme, cx),
                theme,
                true,
            ));

            let mut cursor_buttons = div().flex().flex_row().items_center().gap_2();
            for (value, label) in [
                ("block", "Block"),
                ("underline", "Underline"),
                ("bar", "Bar"),
            ] {
                let selected = draft.cursor_style == value;
                cursor_buttons = cursor_buttons.child(
                    modal_button(self.tr(label), theme)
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
                        .clickable(cx.listener(move |this, _, _, cx| {
                            this.set_display_cursor_style(value, cx);
                        })),
                );
            }
            let blink = draft.cursor_blink;
            cursor_buttons = cursor_buttons.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .ml_2()
                    .h(px(30.0))
                    .cursor_pointer()
                    .clickable(cx.listener(|this, _, _, cx| {
                        this.toggle_display_cursor_blink(cx);
                    }))
                    .child(
                        div()
                            .size(px(15.0))
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(if blink {
                                theme.accent
                            } else {
                                theme.border_strong
                            }))
                            .bg(rgb(if blink { theme.accent } else { theme.bg_field }))
                            .text_color(rgb(theme.accent_contrast))
                            .text_size(px(11.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if blink { "✓" } else { "" }),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(theme.fg))
                            .child(self.tr("Blink").to_string()),
                    ),
            );
            body = body.child(self.display_setting_row(
                "Cursor",
                "Shape of the terminal cursor",
                cursor_buttons.into_any_element(),
                theme,
                false,
            ));

            let scrollback = draft.terminal_scrollback;
            body = body.child(self.display_setting_row(
                "Scrollback",
                "Terminal history retained per session",
                self.display_stepper_control(
                    DisplayField::Scrollback,
                    scrollback.to_string(),
                    self.tr("lines"),
                    (scrollback as f32 / 100_000.0).max(0.04),
                    theme,
                    cx,
                    |this, cx| this.adjust_display_scrollback(-1000, cx),
                    |this, cx| this.adjust_display_scrollback(1000, cx),
                ),
                theme,
                false,
            ));

            let has_image = !draft.background_image.is_empty();
            let image_label = if has_image {
                std::path::Path::new(&draft.background_image)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(draft.background_image.as_str())
                    .to_string()
            } else {
                self.tr("None").to_string()
            };
            let remove_button: AnyElement = if has_image {
                modal_button(self.tr("Remove"), theme)
                    .clickable(cx.listener(|this, _, _, cx| {
                        this.remove_display_background(cx);
                    }))
                    .into_any_element()
            } else {
                modal_button(self.tr("Remove"), theme)
                    .text_color(rgb(theme.fg_faint))
                    .into_any_element()
            };
            body = body.child(
                self.display_setting_row(
                    "Background image",
                    "A picture behind the terminal",
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(rgb(theme.fg_dim))
                                .child(image_label),
                        )
                        .child(modal_button(self.tr("Choose Image…"), theme).clickable(
                            cx.listener(|this, _, _, cx| this.pick_display_background(cx)),
                        ))
                        .child(remove_button)
                        .into_any_element(),
                    theme,
                    false,
                ),
            );

            let opacity_control = div()
                .opacity(if has_image { 1.0 } else { 0.45 })
                .w_full()
                .child(self.display_stepper_control(
                    DisplayField::Opacity,
                    draft.background_opacity.to_string(),
                    "%",
                    draft.background_opacity as f32 / 100.0,
                    theme,
                    cx,
                    |this, cx| {
                        if this
                            .display_draft
                            .as_ref()
                            .is_some_and(|d| !d.background_image.is_empty())
                        {
                            this.adjust_display_opacity(-5, cx);
                        }
                    },
                    |this, cx| {
                        if this
                            .display_draft
                            .as_ref()
                            .is_some_and(|d| !d.background_image.is_empty())
                        {
                            this.adjust_display_opacity(5, cx);
                        }
                    },
                ));
            body = body.child(self.display_setting_row(
                "Background opacity",
                "100% hides the image; lower values show it through the terminal color",
                opacity_control.into_any_element(),
                theme,
                false,
            ));

            let mut fit_buttons = div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .opacity(if has_image { 1.0 } else { 0.45 });
            for (value, label) in [("cover", "Fill"), ("contain", "Fit"), ("repeat", "Tile")] {
                let selected = draft.background_fit == value;
                fit_buttons = fit_buttons.child(
                    modal_button(self.tr(label), theme)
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
                        .clickable(cx.listener(move |this, _, _, cx| {
                            if this
                                .display_draft
                                .as_ref()
                                .is_some_and(|d| !d.background_image.is_empty())
                            {
                                this.set_display_background_fit(value, cx);
                            }
                        })),
                );
            }
            body = body.child(self.display_setting_row(
                "Image fit",
                "How the picture fills the terminal area",
                fit_buttons.into_any_element(),
                theme,
                false,
            ));
        }
        if let Some(error) = self.display_draft.as_ref().and_then(|d| d.error.as_ref()) {
            body = body.child(
                div()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme.red))
                    .text_color(rgb(theme.red))
                    .text_size(px(11.0))
                    .child(self.error_text(error)),
            );
        }

        let buttons = vec![
            modal_button(self.tr("Restore Defaults"), theme)
                .clickable(cx.listener(|this, _, _, cx| this.reset_display_settings(cx)))
                .into_any_element(),
            div().flex_1().into_any_element(),
            modal_button(self.tr("Cancel"), theme)
                .clickable(cx.listener(|this, _, _, cx| this.cancel_display_settings(cx)))
                .into_any_element(),
            modal_primary_button(self.tr("Apply"), theme)
                .clickable(cx.listener(|this, _, _, cx| this.apply_display_settings(cx)))
                .into_any_element(),
        ];
        self.modal_card_panel(
            self.tr("Display Settings"),
            None,
            560.0,
            theme,
            body.into_any_element(),
            buttons,
            cx,
        )
    }

    pub fn render_update_dialog(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::updater::{RELEASES_URL, UpdateState};
        let mut body = div().flex().flex_col().gap_2().text_size(px(12.0));
        let mut release_url: Option<String> = None;
        match &self.update_state {
            UpdateState::Idle | UpdateState::Checking => {
                body = body.child(muted(self.tr("Checking for updates…"), theme));
            }
            UpdateState::UpToDate { current } => {
                body = body.child(div().text_color(rgb(theme.fg)).child(
                    self.tr_args("EdgeTerm {current} is up to date.", &[("current", current)]),
                ));
            }
            UpdateState::Available { current, release } => {
                release_url = Some(release.url.clone());
                body = body.child(div().text_color(rgb(theme.fg)).child(self.tr_args(
                    "Version {version} is available — you have {current}.",
                    &[("version", &release.version), ("current", current)],
                )));
                if !release.body.trim().is_empty() {
                    let notes: Vec<&str> = release.body.lines().take(12).collect();
                    body = body.child(
                        div()
                            .text_color(rgb(theme.fg_dim))
                            .text_size(px(11.0))
                            .child(notes.join("\n")),
                    );
                }
                body = body.child(muted(
                    self.tr("Download the new version from the releases page."),
                    theme,
                ));
            }
            UpdateState::Downloading {
                version,
                downloaded,
                total,
            } => {
                body = body.child(div().text_color(rgb(theme.fg)).child(
                    self.tr_args("Downloading EdgeTerm {version}…", &[("version", version)]),
                ));
                let progress = match total {
                    Some(total) if *total > 0 => {
                        (*downloaded as f32 / *total as f32).clamp(0.0, 1.0)
                    }
                    _ => 0.0,
                };
                body = body.child(
                    div()
                        .w_full()
                        .h(px(4.0))
                        .rounded_full()
                        .bg(rgb(theme.border))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(progress.max(0.02)))
                                .rounded_full()
                                .bg(rgb(theme.accent)),
                        ),
                );
                let label = match total {
                    Some(total) => self.tr_args(
                        "{downloaded} of {total}",
                        &[
                            ("downloaded", &crate::state::format_bytes(*downloaded)),
                            ("total", &crate::state::format_bytes(*total)),
                        ],
                    ),
                    None => self.tr_args(
                        "{downloaded} downloaded",
                        &[("downloaded", &crate::state::format_bytes(*downloaded))],
                    ),
                };
                body = body.child(muted(label, theme));
            }
            UpdateState::Installing { version } => {
                body = body.child(div().text_color(rgb(theme.fg)).child(self.tr_args(
                    "Installing EdgeTerm {version} and restarting…",
                    &[("version", version)],
                )));
            }
            UpdateState::Error { message } => {
                release_url = Some(RELEASES_URL.to_string());
                body = body.child(
                    div()
                        .text_color(rgb(theme.red))
                        .text_size(px(12.0))
                        .child(self.error_text(message)),
                );
            }
        }
        let download = match &self.update_state {
            UpdateState::Available { release, .. } => release.download.clone(),
            _ => None,
        };
        let buttons = div()
            .flex()
            .flex_row()
            .gap_2()
            .child(div().flex_grow(1.0))
            .when_some(release_url, |row, url| {
                row.child(
                    ui_button(self.tr("Open Releases"), theme).clickable(cx.listener(
                        move |this, _, _, cx| {
                            this.open_release_page(&url, cx);
                        },
                    )),
                )
            })
            .when_some(download, |row, _| {
                row.child(
                    accent_button(self.tr("Download and Install"), theme).clickable(cx.listener(
                        |this, _, _, cx| {
                            this.install_update(cx);
                        },
                    )),
                )
            })
            .child(
                accent_button(self.tr("Close"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.dialog = None;
                    this.focus_kind = FocusKind::Terminal;
                    cx.notify();
                })),
            )
            .into_any_element();
        self.dialog_panel(
            self.tr("Check for Updates"),
            520.0,
            theme,
            body.into_any_element(),
            buttons,
        )
    }

    pub fn render_shortcuts_dialog(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dialog::Shortcuts { recording, message }) = self.dialog.as_ref() else {
            return div().into_any_element();
        };
        let recording = recording.clone();
        let message = message.clone();
        let table = self
            .shortcuts_draft
            .as_ref()
            .unwrap_or(&self.settings.shortcuts);
        let mut body = div().flex().flex_col().gap_1().text_size(px(12.0));
        body = body.child(muted(
            self.tr(
                "Click a binding, then press the new key combination. Escape cancels recording.",
            ),
            theme,
        ));
        for command in COMMANDS {
            let id = command.id.to_string();
            let is_recording = recording.as_deref() == Some(command.id);
            let label = table.label(command.id);
            let clear_id = command.id.to_string();
            let binding = if is_recording {
                self.tr("Press keys…").to_string()
            } else if label.is_empty() {
                self.tr("Unassigned").to_string()
            } else {
                label
            };
            let has_binding = !table.label(command.id).is_empty();
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .py(px(2.0))
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .child(
                        div()
                            .w(px(170.0))
                            .text_color(rgb(theme.fg))
                            .child(self.tr(command.label)),
                    )
                    .child(
                        div()
                            .flex_grow(1.0)
                            .text_color(rgb(theme.fg_faint))
                            .text_size(px(10.0))
                            .child(self.tr(command.hint)),
                    )
                    .child(
                        div()
                            .min_w(px(120.0))
                            .px_2()
                            .py(px(2.0))
                            .rounded_sm()
                            .bg(rgb(if is_recording {
                                theme.accent
                            } else {
                                theme.bg_field
                            }))
                            .text_color(rgb(if is_recording {
                                theme.accent_contrast
                            } else {
                                theme.fg
                            }))
                            .text_size(px(11.0))
                            .cursor_pointer()
                            .clickable(cx.listener(move |this, _, _, cx| {
                                this.start_shortcut_recording(&id, cx);
                            }))
                            .child(binding),
                    )
                    .child(
                        small_button(self.tr("Clear"), theme)
                            .when(!has_binding, |button| button.opacity(0.4))
                            .clickable(cx.listener(move |this, _, _, cx| {
                                if has_binding {
                                    this.clear_shortcut(&clear_id, cx);
                                }
                            })),
                    ),
            );
        }
        body = body.child(
            div()
                .text_color(rgb(theme.fg_faint))
                .text_size(px(10.0))
                .child(self.tr_args(
                    "Fixed: {key} switches to tab N",
                    &[(
                        "key",
                        &if cfg!(target_os = "macos") {
                            "⌘1–⌘9".to_string()
                        } else {
                            "Alt+1–Alt+9".to_string()
                        },
                    )],
                )),
        );
        if let Some(message) = message {
            body = body.child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(self.error_text(&message)),
            );
        }
        let buttons = div()
            .flex()
            .flex_row()
            .gap_2()
            .child(
                ui_button(self.tr("Reset Defaults"), theme)
                    .clickable(cx.listener(|this, _, _, cx| this.reset_shortcuts(cx))),
            )
            .child(div().flex_grow(1.0))
            .child(
                ui_button(self.tr("Cancel"), theme).clickable(cx.listener(|this, _, _, cx| {
                    this.cancel_dialog(cx);
                })),
            )
            .child(
                accent_button(self.tr("Apply"), theme)
                    .clickable(cx.listener(|this, _, window, cx| this.confirm_dialog(window, cx))),
            )
            .into_any_element();
        self.dialog_panel(
            "Keyboard Shortcuts",
            700.0,
            theme,
            body.into_any_element(),
            buttons,
        )
    }

    pub fn render_about_dialog(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(12.0))
            .child(
                div()
                    .text_color(rgb(theme.accent))
                    .text_size(px(20.0))
                    .font_weight(gpui::FontWeight::BOLD)
                    .child("EdgeTerm"),
            )
            .child(muted(
                self.tr_args(
                    "Version {version}",
                    &[("version", env!("CARGO_PKG_VERSION"))],
                ),
                theme,
            ))
            .child(
                div()
                    .text_color(rgb(theme.fg))
                    .child(self.tr("A fast terminal, SSH, SFTP/FTP, Telnet and serial client.")),
            )
            .child(div().text_color(rgb(theme.fg_dim)).child(self.tr(
                "Pure Rust rewrite on GPUI — sessions, file browser, sender, themes and shortcuts.",
            )))
            .child(muted(
                self.tr("Native Rust + GPUI build sharing the original EdgeTerm core service."),
                theme,
            ))
            .into_any_element();
        let buttons = div()
            .flex()
            .flex_row()
            .gap_2()
            .child(accent_button(self.tr("OK"), theme).clickable(cx.listener(
                |this, _, window, cx| {
                    this.confirm_dialog(window, cx);
                },
            )))
            .into_any_element();
        self.dialog_panel("About EdgeTerm", 480.0, theme, body, buttons)
    }

    pub fn render_message_dialog(
        &self,
        title: &str,
        body: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = div()
            .text_color(rgb(theme.fg))
            .text_size(px(12.0))
            .child(body.to_string())
            .into_any_element();
        let buttons = div()
            .flex()
            .flex_row()
            .gap_2()
            .child(accent_button(self.tr("OK"), theme).clickable(cx.listener(
                |this, _, window, cx| {
                    this.confirm_dialog(window, cx);
                },
            )))
            .into_any_element();
        self.dialog_panel(title, 480.0, theme, body, buttons)
    }

    fn toggle_ssh_alias(&mut self, alias: &str, cx: &mut Context<Self>) {
        if let Some(Dialog::SshConfig { selected, .. }) = self.dialog.as_mut()
            && !selected.remove(alias)
        {
            selected.insert(alias.to_string());
        }
        cx.notify();
    }

    pub fn render_ssh_config_dialog(
        &self,
        preview: &edgeterm_core::ssh_config::SshConfigPreview,
        selected: &std::collections::BTreeSet<String>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = div().flex().flex_col().gap_1().text_size(px(12.0));
        body = body.child(muted(
            self.tr_args("File: {path}", &[("path", &preview.path)]),
            theme,
        ));
        body = body.child(muted(
            self.tr_args(
                "{count} host(s) found — untick any you do not want.",
                &[("count", &preview.entries.len().to_string())],
            ),
            theme,
        ));
        for entry in &preview.entries {
            let alias = entry.alias.clone();
            let checked = selected.contains(&entry.alias);
            let existing = entry.existing_name.clone();
            let auth_label = self.tr(match entry.auth {
                edgeterm_core::model::AuthKind::Password => "Password",
                edgeterm_core::model::AuthKind::PublicKey => "Private key",
                edgeterm_core::model::AuthKind::Agent => "SSH agent",
            });
            let existing_label = existing
                .as_deref()
                .map(|name| self.tr_args(" · updates {name}", &[("name", name)]))
                .unwrap_or_default();
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(if checked {
                        theme.bg_active
                    } else {
                        theme.bg_field
                    }))
                    .cursor_pointer()
                    .clickable(cx.listener(move |this, _, _, cx| {
                        this.toggle_ssh_alias(&alias, cx);
                    }))
                    .child(
                        div()
                            .size(px(14.0))
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(theme.border_strong))
                            .bg(rgb(if checked {
                                theme.accent
                            } else {
                                theme.bg_panel
                            }))
                            .text_color(rgb(theme.accent_contrast))
                            .text_size(px(10.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if checked { "✓" } else { "" }),
                    )
                    .child(
                        div()
                            .w(px(130.0))
                            .text_color(rgb(theme.fg))
                            .child(entry.alias.clone()),
                    )
                    .child(
                        div()
                            .flex_grow(1.0)
                            .text_color(rgb(theme.fg_dim))
                            .text_size(px(11.0))
                            .truncate()
                            .child(format!(
                                "{}@{}:{} · {}{}",
                                entry.username,
                                entry.host,
                                entry.port,
                                auth_label,
                                existing_label
                            )),
                    ),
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
                accent_button(self.tr("Import"), theme)
                    .clickable(cx.listener(|this, _, window, cx| this.confirm_dialog(window, cx))),
            )
            .into_any_element();
        self.dialog_panel(
            "Import SSH Config",
            720.0,
            theme,
            body.into_any_element(),
            buttons,
        )
    }

    pub fn settings_dialog_open(&self) -> bool {
        matches!(self.dialog, Some(Dialog::Settings))
    }

    pub fn shortcut_dialog_recording(&self) -> Option<String> {
        match &self.dialog {
            Some(Dialog::Shortcuts { recording, .. }) => recording.clone(),
            _ => None,
        }
    }

    pub fn settings_focus_dialog(&mut self, cx: &mut Context<Self>) {
        self.focus_kind = FocusKind::Dialog;
        cx.notify();
    }
}
