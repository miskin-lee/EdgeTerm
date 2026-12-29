//! File browser rendering shared by the Filer side panel and the dual-pane
//! SFTP/FTP workspace.

use gpui::prelude::*;
use gpui::{AnyElement, Context, MouseButton, MouseDownEvent, div, px, rgb};

use edgeterm_core::model::{FileEntry, SessionKind};

use crate::state::{
    BrowserState, ContextAction, ContextItem, ContextMenu, EdgeTermApp, FileItem, FocusKind,
    SessionUi, SideRef, SortKey,
};
use crate::theme::Theme;
use crate::transfer::format_bytes;
use crate::ui::{ClickExt, muted, small_button, tip, ui_button};

fn file_icon_glyph(entry: &FileEntry, theme: &Theme) -> (&'static str, u32) {
    if entry.is_dir {
        return ("▣", theme.dir_label);
    }
    if entry.is_symlink {
        return ("↪", theme.symlink_label);
    }
    let name = entry.name.to_lowercase();
    let extension = name.rsplit('.').next().unwrap_or("");
    match extension {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" => ("▧", theme.yellow),
        "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" => ("▤", theme.yellow),
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "c" | "h" | "cpp" | "java" | "sh"
        | "json" | "toml" | "yaml" | "yml" => ("⌘", theme.accent),
        "md" | "txt" | "log" | "conf" | "cfg" | "ini" => ("≡", theme.fg_dim),
        _ => ("·", theme.fg_faint),
    }
}

impl EdgeTermApp {
    pub fn file_context_menu(
        &mut self,
        side: SideRef,
        item: Option<FileItem>,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let remote = self.side_is_remote(&side);
        let busy = self
            .browser_ref(&side)
            .map(|browser| browser.loading)
            .unwrap_or(false);
        let folder = self.side_path(&side);
        let selected: Vec<FileItem> = self
            .browser_ref(&side)
            .map(|browser| browser.selected_items())
            .unwrap_or_default();
        let mut items = Vec::new();
        let plain = |label: String, action: ContextAction, disabled: bool| ContextItem {
            label,
            shortcut: None,
            disabled,
            action,
            separator: false,
            checked: None,
            mark: None,
            children: Vec::new(),
            indent: 0,
            ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
        };
        match item {
            Some(entry) => {
                items.push(plain(
                    self.tr_args("Open {name}", &[("name", &entry.name)]),
                    ContextAction::FileOpen(side.clone(), entry.clone()),
                    busy,
                ));
                if !entry.is_dir {
                    items.push(plain(
                        self.tr_args("Download {name}", &[("name", &entry.name)]),
                        ContextAction::FileDownload(side.clone()),
                        busy,
                    ));
                    let recent = &self.settings.open_with_apps;
                    let mut children = Vec::new();
                    for app in recent {
                        children.push(plain(
                            app.clone(),
                            ContextAction::FileOpenWith(side.clone(), entry.clone(), app.clone()),
                            false,
                        ));
                    }
                    children.push(plain(
                        if recent.is_empty() {
                            "Open With…".into()
                        } else {
                            "Other…".into()
                        },
                        ContextAction::FileOpenWithDialog(side.clone(), entry.clone()),
                        false,
                    ));
                    items.push(ContextItem {
                        label: String::from("Open With"),
                        children,
                        ..plain(
                            String::new(),
                            ContextAction::FileOpenWithDialog(side.clone(), entry.clone()),
                            false,
                        )
                    });
                }
                items.push(plain(
                    "Rename...".into(),
                    ContextAction::FileRename(side.clone()),
                    busy,
                ));
                items.push(plain(
                    "Delete".into(),
                    ContextAction::FileDelete(side.clone()),
                    busy,
                ));
                items.push(ContextItem {
                    separator: true,
                    ..plain(
                        String::new(),
                        ContextAction::FileRefresh(side.clone()),
                        false,
                    )
                });
                let paths: Vec<String> = if selected.is_empty() {
                    vec![entry.path.clone()]
                } else {
                    selected.iter().map(|item| item.path.clone()).collect()
                };
                let names: Vec<String> = if selected.is_empty() {
                    vec![entry.name.clone()]
                } else {
                    selected.iter().map(|item| item.name.clone()).collect()
                };
                items.push(plain(
                    format!("Copy Path{}", if paths.len() > 1 { "s" } else { "" }),
                    ContextAction::FileCopyPath(paths),
                    false,
                ));
                items.push(plain(
                    format!("Copy Name{}", if names.len() > 1 { "s" } else { "" }),
                    ContextAction::FileCopyName(names),
                    false,
                ));
                if remote {
                    items.push(plain(
                        self.tr_args(
                            "Download {count} Items…",
                            &[("count", &selected.len().max(1).to_string())],
                        ),
                        ContextAction::FileDownload(side.clone()),
                        busy,
                    ));
                    items.push(plain(
                        self.tr_args(
                            "Delete {count} Items…",
                            &[("count", &selected.len().max(1).to_string())],
                        ),
                        ContextAction::FileDelete(side.clone()),
                        busy,
                    ));
                }
            }
            None => {
                let browser = self.browser_ref(&side);
                let (sort_key, ascending) = browser
                    .map(|browser| (browser.sort_key, browser.ascending))
                    .unwrap_or((SortKey::Name, true));
                let sort_item = |label: &'static str, key: SortKey| ContextItem {
                    label: label.to_string(),
                    shortcut: None,
                    disabled: false,
                    action: ContextAction::FileSortBy(side.clone(), key, ascending),
                    separator: false,
                    checked: Some(sort_key == key),
                    mark: Some(crate::state::ContextMark::Radio),
                    children: Vec::new(),
                    indent: 0,
                    ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
                };
                items.push(ContextItem {
                    label: self.tr("Sort by").to_string(),
                    children: vec![
                        sort_item("Name", SortKey::Name),
                        sort_item("Size", SortKey::Size),
                        sort_item("Modified", SortKey::Modified),
                    ],
                    ..plain(
                        String::new(),
                        ContextAction::FileRefresh(side.clone()),
                        false,
                    )
                });
                items.push(plain(
                    "New File...".into(),
                    ContextAction::FileNewFile(side.clone()),
                    busy,
                ));
                items.push(plain(
                    "New Folder...".into(),
                    ContextAction::FileMkdir(side.clone()),
                    busy,
                ));
                if remote {
                    items.push(plain(
                        "Upload...".into(),
                        ContextAction::FileUpload(side.clone()),
                        busy,
                    ));
                }
                items.push(plain(
                    "Copy Folder Path".into(),
                    ContextAction::FileCopyPath(vec![folder.clone()]),
                    false,
                ));
                items.push(plain(
                    "Refresh".into(),
                    ContextAction::FileRefresh(side.clone()),
                    false,
                ));
            }
        }
        self.context_menu = Some(ContextMenu {
            x,
            y,
            items,
            align_right: false,
        });
        cx.notify();
    }

    fn render_browser_toolbar(
        &self,
        side: &SideRef,
        browser: &BrowserState,
        theme: Theme,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let remote = self.side_is_remote(side);
        let path = browser.display_path().to_string();
        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(rgb(theme.border));
        let icon = |path: &'static str, label: &str, action: ContextAction| {
            crate::ui::icon_button(path, theme)
                .id(crate::ui::next_click_id())
                .tooltip(tip(label.to_string(), theme))
                .clickable(cx.listener(move |this, _, _, cx| {
                    this.perform_context_action(action.clone(), cx);
                }))
        };
        bar = bar
            .child(icon(
                "ui/up.svg",
                self.tr("Up"),
                ContextAction::FileUp(side.clone()),
            ))
            .child(icon(
                "ui/home.svg",
                self.tr("Home"),
                ContextAction::FileHome(side.clone()),
            ))
            .child(
                crate::ui::icon_button("ui/terminal.svg", theme)
                    .id(crate::ui::next_click_id())
                    .tooltip(crate::ui::tip(
                        format!(
                            "{} ({})",
                            self.tr("Terminal folder"),
                            self.settings.shortcuts.label("revealCwd")
                        ),
                        theme,
                    ))
                    .clickable(cx.listener(|this, _, _, cx| this.reveal_cwd(cx))),
            )
            .child(icon(
                "ui/refresh.svg",
                self.tr("Refresh"),
                ContextAction::FileRefresh(side.clone()),
            ))
            .child(icon(
                "ui/folder-plus.svg",
                self.tr("New Folder"),
                ContextAction::FileMkdir(side.clone()),
            ));
        bar = bar.child(icon(
            "ui/file-plus.svg",
            self.tr("New File"),
            ContextAction::FileNewFile(side.clone()),
        ));
        bar = bar.child(icon(
            "ui/pencil.svg",
            self.tr("Rename"),
            ContextAction::FileRename(side.clone()),
        ));
        bar = bar.child(icon(
            "ui/trash.svg",
            self.tr("Delete"),
            ContextAction::FileDelete(side.clone()),
        ));
        if remote {
            bar = bar.child(icon(
                "ui/upload.svg",
                self.tr("Upload"),
                ContextAction::FileUpload(side.clone()),
            ));
            bar = bar.child(icon(
                "ui/download.svg",
                self.tr("Download"),
                ContextAction::FileDownload(side.clone()),
            ));
        }
        let path_side = side.clone();
        let editing_path = self.focus_kind == FocusKind::FilerPath(side.clone());
        if editing_path {
            if let Some((_, edit)) = self.filer_path_edit.as_ref() {
                bar = bar.child(
                    div()
                        .flex_grow(1.0)
                        .min_w(px(0.0))
                        .child(self.render_text_field(
                            &edit.value,
                            edit.cursor,
                            true,
                            theme,
                            self.tr("Path"),
                            22.0,
                            false,
                        )),
                );
            }
        } else {
            bar = bar.child(
                div()
                    .id(crate::ui::next_click_id())
                    .flex_grow(1.0)
                    .min_w(px(0.0))
                    .px_1()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(theme.bg_field))
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .truncate()
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgb(theme.bg_hover)))
                    .tooltip(tip(path.clone(), theme))
                    .clickable(cx.listener(move |this, _, _, cx| {
                        this.begin_filer_path_edit(path_side.clone(), cx);
                    }))
                    .child(path),
            );
        }
        if compact {
            bar = bar.child(icon(
                "ui/sort.svg",
                self.tr("Sort by"),
                ContextAction::FileToggleSort(side.clone()),
            ));
        }
        bar.into_any_element()
    }

    fn render_browser_entries(
        &self,
        side: &SideRef,
        browser: &BrowserState,
        theme: Theme,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entries = browser.sorted_entries();
        let mut list = div().flex().flex_col().py_1();
        if entries.is_empty() {
            list = list.child(
                div()
                    .px_2()
                    .py_3()
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(11.0))
                    .child(if browser.loading {
                        self.tr("Loading…").to_string()
                    } else if let Some(error) = &browser.error {
                        self.error_text(error)
                    } else {
                        self.tr("Empty folder").to_string()
                    }),
            );
        }
        for entry in entries {
            let selected = browser.selected.contains(&entry.path);
            let item = FileItem {
                path: entry.path.clone(),
                name: entry.name.clone(),
                is_dir: entry.is_dir,
                is_symlink: entry.is_symlink,
            };
            let click_side = side.clone();
            let click_item = item.clone();
            let menu_side = side.clone();
            let menu_item = item.clone();
            let name_color = if entry.is_dir {
                theme.dir_label
            } else if entry.is_symlink {
                theme.symlink_label
            } else {
                theme.fg
            };
            let size_text = if entry.is_dir || entry.is_symlink {
                String::new()
            } else {
                format_bytes(entry.size)
            };
            let modified = entry
                .modified
                .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
                .map(|time| {
                    time.with_timezone(&chrono::Local)
                        .format("%Y/%m/%d %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            let (glyph, glyph_color) = file_icon_glyph(entry, &theme);
            let mut tooltip_text = entry.path.clone();
            let mut details: Vec<String> = Vec::new();
            details.push(if entry.is_dir {
                self.tr("Folder").to_string()
            } else if entry.is_symlink {
                self.tr("Link").to_string()
            } else {
                self.tr("File").to_string()
            });
            if !entry.is_dir && !entry.is_symlink {
                details.push(format_bytes(entry.size));
            }
            if let Some(mode) = entry.permissions {
                details.push(self.tr_args("Mode {mode}", &[("mode", &format!("{mode:04o}"))]));
            }
            if let Some(owner) = &entry.owner {
                match &entry.group {
                    Some(group) => details.push(format!("{owner}:{group}")),
                    None => details.push(owner.clone()),
                }
            }
            if !modified.is_empty() {
                details.push(modified.clone());
            }
            tooltip_text.push('\n');
            tooltip_text.push_str(&details.join(" · "));
            let mut row = div()
                .id(format!("file-entry-{:?}-{}", side, entry.path))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .py(px(2.0))
                .text_size(px(12.0))
                .text_color(rgb(name_color))
                .bg(rgb(if selected {
                    theme.bg_active
                } else {
                    theme.bg_panel
                }))
                .cursor_pointer()
                .hover(move |style| style.bg(rgb(theme.bg_hover)))
                .tooltip(tip(tooltip_text, theme))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.file_entry_clicked(click_side.clone(), click_item.clone(), event, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.file_entry_menu_clicked(&menu_side, &menu_item, cx);
                        this.file_context_menu(
                            menu_side.clone(),
                            Some(menu_item.clone()),
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                            cx,
                        );
                    }),
                )
                .child(
                    div()
                        .w(px(16.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(if entry.is_symlink {
                            div()
                                .text_color(rgb(glyph_color))
                                .child(glyph)
                                .into_any_element()
                        } else {
                            let icon = crate::file_icons::resolve(
                                &entry.name,
                                entry.is_dir,
                                theme.mode.is_light(),
                            );
                            gpui::img(gpui::SharedString::from(format!("icons/{icon}.png")))
                                .w(px(16.0))
                                .h(px(16.0))
                                .into_any_element()
                        }),
                )
                .child(
                    div()
                        .flex_grow(1.0)
                        .min_w(px(0.0))
                        .truncate()
                        .child(entry.name.clone()),
                );
            if self.side_is_remote(side) {
                // A remote file is downloaded into the staging folder while
                // the pointer is held; the payload resolver waits for a large
                // file to finish landing instead of dropping the drag.
                let staged = self.remote_drag_staging.clone();
                let drag_side = side.clone();
                let drag_item = item.clone();
                let release_item = item.clone();
                row = row
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, _| {
                            this.prepare_remote_drag(drag_side.clone(), drag_item.clone());
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, _| {
                            this.release_remote_drag(&release_item.path);
                        }),
                    )
                    .on_drag(item.clone(), |_, _, _, cx| cx.new(|_| gpui::Empty))
                    .external_drag_payload(move |item: &FileItem, _, _| {
                        let entry = staged.lock().get(&item.path).cloned()?;
                        entry
                            .handed
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                        let path = entry.wait_ready()?;
                        Some(gpui::ExternalDragPayload::Files(gpui::FileDragPaths::new(
                            vec![(path, item.is_dir)],
                        )))
                    });
            } else {
                row = row
                    .on_drag(item.clone(), |_, _, _, cx| cx.new(|_| gpui::Empty))
                    .external_drag_payload(|item: &FileItem, _, _| {
                        Some(gpui::ExternalDragPayload::Files(gpui::FileDragPaths::new(
                            vec![(std::path::PathBuf::from(&item.path), item.is_dir)],
                        )))
                    });
            }
            if !compact {
                row = row
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_shrink_0()
                            .text_right()
                            .text_color(rgb(theme.fg_faint))
                            .text_size(px(11.0))
                            .child(size_text),
                    )
                    .child(
                        div()
                            .w(px(104.0))
                            .flex_shrink_0()
                            .text_color(rgb(theme.fg_faint))
                            .text_size(px(10.0))
                            .truncate()
                            .child(modified),
                    );
            } else if !size_text.is_empty() {
                row = row.child(
                    div()
                        .flex_shrink_0()
                        .text_color(rgb(theme.fg_faint))
                        .text_size(px(10.0))
                        .child(size_text),
                );
            }
            list = list.child(row);
        }
        let drop_side = side.clone();
        div()
            .id(format!("browser-{:?}", side))
            .flex_grow(1.0)
            .min_h(px(0.0))
            .overflow_y_scroll()
            .on_drop(
                cx.listener(move |this, paths: &gpui::ExternalPaths, _, cx| {
                    let dropped: Vec<String> = paths
                        .paths()
                        .iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect();
                    this.drop_local_paths(drop_side.clone(), dropped, cx);
                }),
            )
            .child(list)
            .into_any_element()
    }

    fn render_browser(
        &self,
        side: &SideRef,
        theme: Theme,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(browser) = self.browser_ref(side) else {
            return div().into_any_element();
        };
        let title = self.side_title(side);
        let selected = browser.selected.len();
        let footer = if let Some(error) = &browser.error {
            self.error_text(error)
        } else if browser.loading {
            self.tr("Loading…").to_string()
        } else {
            let total = browser
                .listing
                .as_ref()
                .map(|listing| listing.entries.len())
                .unwrap_or(0);
            if selected > 0 {
                self.tr_args(
                    "{selected} of {total} selected",
                    &[
                        ("selected", &selected.to_string()),
                        ("total", &total.to_string()),
                    ],
                )
            } else {
                self.tr_args("{count} items", &[("count", &total.to_string())])
            }
        };
        div()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(theme.surface(theme.bg_panel, self.background_image_path.is_some()))
            .border_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .bg(rgb(theme.bg_panel_alt))
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .child(
                        div()
                            .flex_grow(1.0)
                            .text_color(rgb(theme.fg))
                            .text_size(px(11.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title),
                    )
                    .child(muted(
                        if matches!(side, SideRef::FilerRemote | SideRef::SessionRemote(_)) {
                            "remote"
                        } else {
                            "local"
                        },
                        theme,
                    )),
            )
            .child(self.render_browser_toolbar(side, browser, theme, compact, cx))
            .child(self.render_browser_entries(side, browser, theme, compact, cx))
            .child(
                div()
                    .px_2()
                    .py_1()
                    .border_t_1()
                    .border_color(rgb(theme.border))
                    .text_color(rgb(if browser.error.is_some() {
                        theme.red
                    } else {
                        theme.fg_faint
                    }))
                    .text_size(px(10.0))
                    .truncate()
                    .child(footer),
            )
            .into_any_element()
    }

    fn render_transfer_footer(
        &self,
        session_id: Option<&str>,
        protocol_label: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let transfer = session_id.and_then(|id| self.latest_transfer_for_session(id));
        let mut footer = div()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .py_1()
            .flex_shrink_0()
            .border_t_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.bg_panel_alt))
            .text_size(px(10.0));
        if let Some((id, transfer)) = transfer {
            let status = if transfer.done {
                if transfer.error.is_some() {
                    self.tr("Failed")
                } else {
                    self.tr("Complete")
                }
            } else if transfer.cancelling {
                self.tr("Cancelling")
            } else {
                match transfer.kind {
                    crate::state::TransferKindUi::Upload => self.tr("Uploading"),
                    crate::state::TransferKindUi::Download => self.tr("Downloading"),
                    crate::state::TransferKindUi::Delete => self.tr("Deleting"),
                    crate::state::TransferKindUi::Copy => self.tr("Copying"),
                }
            };
            let size_text = if transfer.total > 0 {
                format!(
                    "{} / {}",
                    format_bytes(transfer.transferred),
                    format_bytes(transfer.total)
                )
            } else {
                format_bytes(transfer.transferred)
            };
            let mut summary = div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_grow(1.0)
                        .min_w(px(0.0))
                        .truncate()
                        .text_color(rgb(theme.fg_dim))
                        .child(format!("{status}: {}", transfer.label)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(rgb(theme.fg_faint))
                        .child(size_text),
                );
            if !transfer.done {
                let cancel_id = id.clone();
                summary = summary.child(small_button(self.tr("Cancel"), theme).clickable(
                    cx.listener(move |this, _, _, cx| {
                        this.cancel_transfer(&cancel_id, cx);
                    }),
                ));
            }
            footer = footer.child(summary);
            let fraction = if transfer.total > 0 {
                (transfer.transferred as f32 / transfer.total as f32).clamp(0.0, 1.0)
            } else if transfer.done && transfer.error.is_none() {
                1.0
            } else {
                0.35
            };
            let bar_color = if transfer.error.is_some() {
                theme.red
            } else if transfer.done {
                theme.green
            } else {
                theme.accent
            };
            footer = footer.child(
                div()
                    .h(px(4.0))
                    .w_full()
                    .rounded_sm()
                    .bg(rgb(theme.bg_field))
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(fraction))
                            .bg(rgb(bar_color)),
                    ),
            );
            if let Some(message) = &transfer.error {
                footer = footer.child(
                    div()
                        .text_color(rgb(theme.red))
                        .truncate()
                        .child(self.error_text(message)),
                );
            }
        } else {
            let modifier = if cfg!(target_os = "macos") {
                "⌘"
            } else {
                "Ctrl"
            };
            let hint = self
                .tr("Select local items to upload or {protocol} items to download; {modifier}-click or Shift-click selects several.")
                .replace("{protocol}", protocol_label)
                .replace("{modifier}", modifier);
            footer = footer.child(div().text_color(rgb(theme.fg_faint)).truncate().child(hint));
        }
        footer.into_any_element()
    }

    pub fn render_filer_panel(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let side = if self.filer.show_local {
            SideRef::FilerLocal
        } else {
            SideRef::FilerRemote
        };
        let remote_session = self.filer.remote_session.clone();
        let has_remote = remote_session.is_some();
        let local_tab = self.filer.show_local;
        let remote_tab = !self.filer.show_local;
        let mut panel = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.surface(theme.bg_panel, self.background_image_path.is_some()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.begin_panel_drag(
                                crate::panel_dock::PanelName::Filer,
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
                                crate::panel_dock::PanelName::Filer,
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .flex_grow(1.0)
                            .text_color(rgb(theme.fg_dim))
                            .text_size(px(11.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(self.tr("Filer")),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .rounded_sm()
                            .bg(rgb(if local_tab {
                                theme.accent
                            } else {
                                theme.bg_field
                            }))
                            .text_color(rgb(if local_tab {
                                theme.accent_contrast
                            } else {
                                theme.fg_dim
                            }))
                            .text_size(px(10.0))
                            .cursor_pointer()
                            .clickable(cx.listener(|this, _, _, cx| {
                                this.filer.show_local = true;
                                let home = this.service.local_home();
                                this.load_local_browser(SideRef::FilerLocal, home, cx);
                            }))
                            .child(self.tr("Local")),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .rounded_sm()
                            .bg(rgb(if remote_tab {
                                theme.accent
                            } else {
                                theme.bg_field
                            }))
                            .text_color(rgb(if remote_tab {
                                theme.accent_contrast
                            } else if has_remote {
                                theme.fg_dim
                            } else {
                                theme.fg_faint
                            }))
                            .text_size(px(10.0))
                            .cursor_pointer()
                            .clickable(cx.listener(|this, _, _, cx| {
                                if this.filer.remote_session.is_none() {
                                    this.toast("Connect an SSH session to browse its files");
                                    cx.notify();
                                    return;
                                }
                                this.filer.show_local = false;
                                this.load_remote_browser(SideRef::FilerRemote, None, cx);
                            }))
                            .child(self.tr("Remote")),
                    ),
            )
            .child(match self.filer_offline_reason() {
                // An SSH shell that browses remote files shows nothing local
                // while it is down, so nobody edits this machine by mistake.
                Some(reason) => div()
                    .flex_grow(1.0)
                    .min_h(px(0.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_3()
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(11.0))
                    .child(reason),
                None => div()
                    .flex()
                    .flex_col()
                    .flex_grow(1.0)
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .p_1()
                    .child(self.render_browser(&side, theme, true, cx)),
            });
        if let Some(session_id) = remote_session.as_deref() {
            panel = panel.child(self.render_transfer_footer(Some(session_id), "SFTP", theme, cx));
        }
        panel.into_any_element()
    }

    pub fn render_file_workspace(
        &self,
        session: &SessionUi,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let local_side = SideRef::SessionLocal(session.id.clone());
        if session.state != crate::state::ConnState::Connected {
            let protocol = session.profile.protocol().to_uppercase();
            let (text, color) = match session.state {
                crate::state::ConnState::Connecting => (
                    self.tr_args("Connecting to {protocol}…", &[("protocol", &protocol)]),
                    theme.fg_dim,
                ),
                crate::state::ConnState::Error => (
                    session.message.clone().unwrap_or_else(|| {
                        self.tr_args("{protocol} unavailable", &[("protocol", &protocol)])
                    }),
                    theme.red,
                ),
                _ => (
                    session.message.clone().unwrap_or_else(|| {
                        self.tr_args("{protocol} disconnected", &[("protocol", &protocol)])
                    }),
                    theme.fg_dim,
                ),
            };
            return div()
                .flex()
                .flex_col()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .bg(rgb(theme.bg_app))
                .child(div().text_color(rgb(color)).text_size(px(12.0)).child(text))
                .child(
                    ui_button(self.tr("Reconnect"), theme).clickable(cx.listener({
                        let id = session.id.clone();
                        move |this, _, _, cx| this.reconnect_session(&id, cx)
                    })),
                )
                .into_any_element();
        }
        let remote_side = SideRef::SessionRemote(session.id.clone());
        let protocol = session.profile.protocol().to_uppercase();
        let local = self.render_browser(&local_side, theme, false, cx);
        let remote = self.render_browser(&remote_side, theme, false, cx);
        let transfer = if session.profile.kind == SessionKind::Sftp
            || session.profile.kind == SessionKind::Ftp
        {
            let upload_side = remote_side.clone();
            let local_for_upload = local_side.clone();
            let download_side = remote_side.clone();
            div()
                .flex()
                .flex_col()
                .justify_center()
                .gap_2()
                .px_1()
                .child(
                    crate::ui::icon_button("ui/upload.svg", theme)
                        .id(crate::ui::next_click_id())
                        .tooltip(tip(self.tr("Upload").to_string(), theme))
                        .clickable(cx.listener(move |this, _, _, cx| {
                            this.upload_selected(local_for_upload.clone(), upload_side.clone(), cx);
                        })),
                )
                .child(
                    crate::ui::icon_button("ui/download.svg", theme)
                        .id(crate::ui::next_click_id())
                        .tooltip(tip(self.tr("Download").to_string(), theme))
                        .clickable(cx.listener(move |this, _, _, cx| {
                            this.download_selected(download_side.clone(), cx);
                        })),
                )
        } else {
            div()
        };
        let mut content = div()
            .flex()
            .flex_row()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0))
            .p_1()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_grow(1.0)
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(local),
            )
            .child(transfer)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_grow(1.0)
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(remote),
            );
        if !session.supports_remote_files() && session.state == crate::state::ConnState::Connected {
            content = content.child(
                div()
                    .absolute()
                    .top(px(40.0))
                    .right(px(12.0))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(theme.menu_bg))
                    .border_1()
                    .border_color(rgb(theme.yellow))
                    .text_color(rgb(theme.fg))
                    .text_size(px(11.0))
                    .child(self.tr_args(
                        "{protocol} browsing is not available for this session",
                        &[("protocol", &protocol)],
                    )),
            );
        }
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(rgb(theme.bg_app))
            .child(content)
            .child(self.render_transfer_footer(Some(&session.id), &protocol, theme, cx))
            .into_any_element()
    }
}
