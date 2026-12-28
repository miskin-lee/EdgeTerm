//! Menu actions that are not tied to a single dialog: profile/group CRUD,
//! import/export, shortcut recording and settings toggles.

use std::path::Path;

use gpui::Context;

use edgeterm_core::model::SessionKind;
use edgeterm_core::transfer_access::TransferKind;

use crate::shortcuts::{COMMANDS, KeyChord, chord_problem};
use crate::state::{
    Dialog, DisplayField, DisplayNumber, DisplaySettingsDraft, EdgeTermApp, EditableText,
    ExportKind, FocusKind, InputAction, InputField, default_file_path,
};

fn non_empty(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Adds the `.edgeterm` suffix when the user left it off, as the baseline's
/// save dialogs do.
fn with_data_extension(path: &str) -> String {
    if path.is_empty() || path.to_ascii_lowercase().ends_with(".edgeterm") {
        path.to_string()
    } else {
        format!("{path}.edgeterm")
    }
}

impl EdgeTermApp {
    // --- import / export ----------------------------------------------------

    pub fn open_input_export(&mut self, kind: ExportKind, cx: &mut Context<Self>) {
        let today = chrono::Local::now().format("%Y-%m-%d");
        let sessions_name = format!("EdgeTerm-Sessions-{today}.edgeterm");
        let settings_name = format!("EdgeTerm-Settings-{today}.edgeterm");
        let (title, default_name) = match kind {
            ExportKind::Sessions => ("Export Sessions", sessions_name.clone()),
            ExportKind::ImportSessions => ("Import Sessions", sessions_name.clone()),
            ExportKind::Settings => ("Export Settings", settings_name.clone()),
            ExportKind::ImportSettings => ("Import Settings", settings_name.clone()),
        };
        let action = match kind {
            ExportKind::Sessions => InputAction::ExportSessionsPath,
            ExportKind::ImportSessions => InputAction::ImportSessionsPath,
            ExportKind::Settings => InputAction::ExportSettingsPath,
            ExportKind::ImportSettings => InputAction::ImportSettingsPath,
        };
        self.open_input_dialog(
            self.tr(title).to_string(),
            vec![InputField {
                key: "path".into(),
                label: self.tr("File").to_string(),
                secret: false,
            }],
            action,
            vec![("path".into(), default_file_path(&default_name))],
            cx,
        );
    }

    pub fn open_input_dialog_ssh_config(&mut self, cx: &mut Context<Self>) {
        let default = self.service.default_ssh_config_path();
        self.open_input_dialog(
            self.tr("Import SSH Config").to_string(),
            vec![InputField {
                key: "path".into(),
                label: self.tr("SSH config file").to_string(),
                secret: false,
            }],
            InputAction::ImportSshConfigPath,
            vec![("path".into(), default)],
            cx,
        );
    }

    pub fn submit_input_action(
        &mut self,
        action: &InputAction,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match action {
            InputAction::ExportSessionsPath => {
                let path = with_data_extension(self.form.get("path").trim());
                if path.is_empty() {
                    return Err(self.tr("Choose a file to write").into());
                }
                let stamp = chrono::Utc::now().to_rfc3339();
                let service = self.service.clone();
                let handle = crate::state::runtime().spawn_blocking(move || {
                    service
                        .export_session_data(&path, &stamp)
                        .map_err(|error| error.to_string())
                });
                cx.spawn(async move |this, cx| {
                    let result = handle.await;
                    let _ = this.update(cx, |app, cx| {
                        match result {
                            Ok(Ok(summary)) => app.toast(app.tr_format(
                                "Exported {} session(s), {} group(s), {} sender command(s)",
                                &[
                                    &summary.profiles.to_string(),
                                    &summary.groups.to_string(),
                                    &summary.sender_commands.to_string(),
                                ],
                            )),
                            Ok(Err(error)) => app
                                .toast(app.tr_args("Export failed: {error}", &[("error", &error)])),
                            Err(error) => app.toast(app.tr_args(
                                "Export failed: {error}",
                                &[("error", &error.to_string())],
                            )),
                        }
                        cx.notify();
                    });
                })
                .detach();
                Ok(())
            }
            InputAction::ImportSessionsPath => {
                let path = self.form.get("path").trim().to_string();
                if path.is_empty() {
                    return Err(self.tr("Choose a file to read").into());
                }
                let service = self.service.clone();
                let path_for_task = path.clone();
                let handle = crate::state::runtime().spawn_blocking(move || {
                    service
                        .read_app_data(&path_for_task)
                        .map_err(|error| error.to_string())
                });
                cx.spawn(async move |this, cx| {
                    let result = handle.await;
                    let _ = this.update(cx, |app, cx| {
                        match result {
                            Ok(Ok(data)) => {
                                app.dialog = Some(Dialog::ImportSessions {
                                    data,
                                    path: path.clone(),
                                });
                                app.focus_kind = FocusKind::Dialog;
                            }
                            Ok(Err(error)) => app
                                .toast(app.tr_args("Import failed: {error}", &[("error", &error)])),
                            Err(error) => app.toast(app.tr_args(
                                "Import failed: {error}",
                                &[("error", &error.to_string())],
                            )),
                        }
                        cx.notify();
                    });
                })
                .detach();
                Ok(())
            }
            InputAction::ExportSettingsPath => {
                let path = with_data_extension(self.form.get("path").trim());
                if path.is_empty() {
                    return Err(self.tr("Choose a file to write").into());
                }
                let stamp = chrono::Utc::now().to_rfc3339();
                let settings = self.settings_json();
                let service = self.service.clone();
                let handle = crate::state::runtime().spawn_blocking(move || {
                    service
                        .export_settings_data(&path, settings, &stamp)
                        .map_err(|error| error.to_string())
                });
                cx.spawn(async move |this, cx| {
                    let result = handle.await;
                    let _ = this.update(cx, |app, cx| {
                        match result {
                            Ok(Ok(())) => app.toast("Settings exported"),
                            Ok(Err(error)) => app
                                .toast(app.tr_args("Export failed: {error}", &[("error", &error)])),
                            Err(error) => app.toast(app.tr_args(
                                "Export failed: {error}",
                                &[("error", &error.to_string())],
                            )),
                        }
                        cx.notify();
                    });
                })
                .detach();
                Ok(())
            }
            InputAction::ImportSettingsPath => {
                let path = self.form.get("path").trim().to_string();
                if path.is_empty() {
                    return Err(self.tr("Choose a file to read").into());
                }
                let service = self.service.clone();
                let handle = crate::state::runtime().spawn_blocking(move || {
                    service
                        .read_app_data(&path)
                        .map_err(|error| error.to_string())
                });
                cx.spawn(async move |this, cx| {
                    let result = handle.await;
                    let _ = this.update(cx, |app, cx| {
                        match result {
                            Ok(Ok(data)) => match data.settings {
                                Some(value)
                                    if value
                                        .as_object()
                                        .is_some_and(|object| !object.is_empty()) =>
                                {
                                    app.dialog = Some(Dialog::ConfirmImportSettings { value });
                                    app.focus_kind = FocusKind::Dialog;
                                }
                                _ => app.toast(app.tr("That file carries no settings")),
                            },
                            Ok(Err(error)) => app
                                .toast(app.tr_args("Import failed: {error}", &[("error", &error)])),
                            Err(error) => app.toast(app.tr_args(
                                "Import failed: {error}",
                                &[("error", &error.to_string())],
                            )),
                        }
                        cx.notify();
                    });
                })
                .detach();
                Ok(())
            }
            InputAction::ImportSshConfigPath => {
                let path = self.form.get("path").trim().to_string();
                if path.is_empty() {
                    return Err(self.tr("Choose an SSH config file").into());
                }
                if !Path::new(&path).exists() {
                    return Err(self.tr("That file does not exist").into());
                }
                let service = self.service.clone();
                let path_for_task = path.clone();
                let handle = crate::state::runtime().spawn_blocking(move || {
                    service
                        .read_ssh_config(&path_for_task)
                        .map_err(|error| error.to_string())
                });
                cx.spawn(async move |this, cx| {
                    let result = handle.await;
                    let _ = this.update(cx, |app, cx| {
                        match result {
                            Ok(Ok(preview)) => {
                                if preview.entries.is_empty() {
                                    app.toast(app.tr("No hosts were found in that file"));
                                } else {
                                    let selected = preview
                                        .entries
                                        .iter()
                                        .map(|entry| entry.alias.clone())
                                        .collect();
                                    app.dialog = Some(Dialog::SshConfig { preview, selected });
                                    app.focus_kind = FocusKind::Dialog;
                                }
                            }
                            Ok(Err(error)) => app
                                .toast(app.tr_args("Import failed: {error}", &[("error", &error)])),
                            Err(error) => app.toast(app.tr_args(
                                "Import failed: {error}",
                                &[("error", &error.to_string())],
                            )),
                        }
                        cx.notify();
                    });
                })
                .detach();
                Ok(())
            }
            InputAction::FilerMkdir(_)
            | InputAction::FilerNewFile(_)
            | InputAction::FilerRename { .. } => self.submit_file_input(action, cx),
            InputAction::SenderRepeat => self.apply_sender_repeat(cx),
            InputAction::XmodemSend {
                session_id,
                block_size,
            } => {
                let path = self.form.get("path").trim().to_string();
                if path.is_empty() {
                    return Err("Choose a file to send".into());
                }
                if !Path::new(&path).is_absolute() {
                    return Err("Enter an absolute file path".into());
                }
                if !Path::new(&path).is_file() {
                    return Err(self.tr("That file does not exist").into());
                }
                let Some(controller) = self
                    .sessions
                    .get(session_id)
                    .map(|session| session.xmodem.clone())
                else {
                    return Err("The session is gone".into());
                };
                self.service.grant_transfer_path(&path, TransferKind::Read);
                let block_size = *block_size;
                crate::state::runtime().spawn(async move {
                    controller.run_send(block_size, path).await;
                });
                Ok(())
            }
            InputAction::XmodemReceive { session_id } => {
                let path = self.form.get("path").trim().to_string();
                if path.is_empty() {
                    return Err("Choose where to save the file".into());
                }
                if !Path::new(&path).is_absolute() {
                    return Err("Enter an absolute file path".into());
                }
                let Some(controller) = self
                    .sessions
                    .get(session_id)
                    .map(|session| session.xmodem.clone())
                else {
                    return Err("The session is gone".into());
                };
                self.service.grant_transfer_path(&path, TransferKind::Write);
                crate::state::runtime().spawn(async move {
                    controller.run_receive(path).await;
                });
                Ok(())
            }
            InputAction::ZmodemSendFiles { respond, .. } => {
                let raw = self.form.get("path").trim().to_string();
                let paths: Vec<String> = raw
                    .split([';', '\n'])
                    .map(|part| part.trim().trim_matches('"').to_string())
                    .filter(|part| !part.is_empty())
                    .collect();
                if paths.is_empty() {
                    return Err("Choose files to send".into());
                }
                for path in &paths {
                    if !Path::new(path).is_absolute() {
                        return Err("Enter an absolute file path".into());
                    }
                    if !Path::new(path).is_file() {
                        return Err(format!("That file does not exist: {path}"));
                    }
                }
                for path in &paths {
                    self.service.grant_transfer_path(path, TransferKind::Read);
                }
                if respond.try_send(paths).is_err() {
                    return Err("The transfer ended before the files were chosen".into());
                }
                Ok(())
            }
            InputAction::ZmodemOffer { respond, .. } => {
                let path = self.form.get("path").trim().to_string();
                if path.is_empty() {
                    return Err("Choose where to save the file".into());
                }
                if !Path::new(&path).is_absolute() {
                    return Err("Enter an absolute file path".into());
                }
                self.service.grant_transfer_path(&path, TransferKind::Write);
                if respond.try_send(Some(path)).is_err() {
                    return Err("The transfer ended before the save location was chosen".into());
                }
                Ok(())
            }
        }
    }

    // --- display settings ---------------------------------------------------

    pub fn open_display_settings(&mut self, cx: &mut Context<Self>) {
        let fonts = self.service.list_system_fonts();
        let mut system_fonts: Vec<String> = Vec::new();
        for font in fonts.iter().filter(|font| font.monospaced) {
            if !system_fonts.contains(&font.name) {
                system_fonts.push(font.name.clone());
            }
        }
        for font in &fonts {
            if !system_fonts.contains(&font.name) {
                system_fonts.push(font.name.clone());
            }
        }
        system_fonts.truncate(60);
        self.display_draft = Some(DisplaySettingsDraft::from_settings(
            &self.settings,
            system_fonts,
        ));
        self.dialog = Some(Dialog::Display);
        self.focus_kind = FocusKind::Dialog;
        self.display_font_menu = None;
        self.display_dialog_scroll
            .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
        cx.notify();
    }

    /// Opens the system file picker for a background image.
    pub fn pick_display_background(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(self.tr("Choose Background Image").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            let path = path.to_string_lossy().into_owned();
                            app.set_display_background_from(&path);
                        }
                    }
                    Ok(Err(error)) => {
                        let message = app.tr_args(
                            "Could not open the image picker: {error}",
                            &[("error", &error.to_string())],
                        );
                        if let Some(draft) = app.display_draft.as_mut() {
                            draft.error = Some(message);
                        }
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Copies `path` into the config directory and points the draft at it.
    pub fn set_display_background_from(&mut self, path: &str) {
        let supported = std::path::Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
                )
            });
        if !supported {
            let message = self
                .tr("Pick a PNG, JPEG, WebP, GIF or BMP image.")
                .to_string();
            if let Some(draft) = self.display_draft.as_mut() {
                draft.error = Some(message);
            }
            return;
        }
        let keep = self
            .display_draft
            .as_ref()
            .map(|draft| draft.background_image.clone())
            .filter(|name| !name.is_empty());
        match self.service.save_background_image(path, keep.as_deref()) {
            Ok(name) => {
                if let Some(draft) = self.display_draft.as_mut() {
                    // A fully opaque backdrop hides the new image, so drop it
                    // into the visible range the first time a picture is set.
                    if draft.background_opacity >= crate::settings::BACKGROUND_OPACITY_DEFAULT {
                        draft.background_opacity = crate::settings::BACKGROUND_OPACITY_FIRST;
                    }
                    // Remember the copy this dialog created so cancelling can
                    // delete it instead of leaking an orphaned file.
                    if Some(&name) != self.settings.background_image.as_ref() {
                        draft.picked_image = Some(name.clone());
                    }
                    draft.background_image = name;
                    draft.error = None;
                }
            }
            Err(error) => {
                if let Some(draft) = self.display_draft.as_mut() {
                    draft.error = Some(error.to_string());
                }
            }
        }
    }

    /// Starts dragging a Display Settings slider at window x, jumping the
    /// value to where the pointer landed.
    pub fn begin_display_slider(&mut self, field: DisplayField, x: f32, cx: &mut Context<Self>) {
        let Some(number) = field.as_number() else {
            return;
        };
        self.display_slider_drag = Some(number);
        self.drag_display_slider(x);
        cx.notify();
    }

    pub fn drag_display_slider(&mut self, x: f32) {
        let Some(number) = self.display_slider_drag else {
            return;
        };
        let bounds = self
            .display_slider_bounds
            .lock()
            .get(&number.field())
            .copied();
        let Some(bounds) = bounds else {
            return;
        };
        let left = f32::from(bounds.origin.x);
        let width = f32::from(bounds.size.width).max(1.0);
        let fraction = ((x - left) / width).clamp(0.0, 1.0);
        let (min, max) = number.range();
        let mut value = min + (max - min) * f64::from(fraction);
        if number == DisplayNumber::Scrollback {
            value = (value / 100.0).round() * 100.0;
        }
        if let Some(draft) = self.display_draft.as_mut() {
            number.write(draft, value);
        }
    }

    pub fn end_display_slider(&mut self) {
        self.display_slider_drag = None;
    }

    /// Opens the inline editor on a Display Settings control, seeded with the
    /// value the draft currently holds.
    pub fn begin_display_edit(
        &mut self,
        field: crate::state::DisplayField,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.display_draft.as_ref() else {
            return;
        };
        let seed = if let Some(number) = field.as_number() {
            number.read(draft)
        } else {
            match field.family_panel() {
                Some(true) => draft.panel_font_family.clone(),
                _ => draft.buffer_font_family.clone(),
            }
        };
        self.display_edit = Some(crate::state::DisplayEdit {
            field,
            text: EditableText::new(seed),
        });
        self.display_font_menu = None;
        cx.notify();
    }

    /// Writes the inline editor's text into the draft and closes it.
    pub fn commit_display_edit(&mut self) {
        let Some(edit) = self.display_edit.take() else {
            return;
        };
        let Some(draft) = self.display_draft.as_mut() else {
            return;
        };
        if let Some(number) = edit.field.as_number() {
            if let Ok(value) = edit.text.value.trim().parse::<f64>() {
                number.write(draft, value);
            }
        } else if let Some(panel) = edit.field.family_panel() {
            let family = edit.text.value.trim().to_string();
            if panel {
                draft.panel_font_family = family;
            } else {
                draft.buffer_font_family = family;
            }
        }
    }

    /// Abandons the inline editor, keeping the value the draft already had.
    pub fn cancel_display_edit(&mut self) {
        self.display_edit = None;
    }

    /// Applies the characters typed into the inline editor, constraining
    /// numeric rows to digits.
    pub fn edit_display_text(&mut self, chunk: &str) {
        let Some(edit) = self.display_edit.as_mut() else {
            return;
        };
        if edit.field.as_number().is_some() {
            chunk
                .chars()
                .filter(|ch| ch.is_ascii_digit())
                .for_each(|ch| edit.text.insert(&ch.to_string()));
        } else {
            edit.text.insert(chunk);
        }
    }

    pub fn apply_display_settings(&mut self, cx: &mut Context<Self>) {
        self.commit_display_edit();
        self.display_font_menu = None;
        let Some(draft) = self.display_draft.take() else {
            return;
        };
        let old_image = self.settings.background_image.clone();
        self.settings.panel_font_size = draft.panel_font_size;
        self.settings.font_size = draft.buffer_font_size;
        self.settings.panel_font_family = non_empty(draft.panel_font_family);
        self.settings.font_family = non_empty(draft.buffer_font_family);
        self.settings.terminal_scrollback = draft.terminal_scrollback;
        self.settings.cursor_style = draft.cursor_style;
        self.settings.cursor_blink = draft.cursor_blink;
        let new_image = non_empty(draft.background_image);
        if let Some(picked) = draft.picked_image
            && Some(&picked) != new_image.as_ref()
        {
            // The copy made by this dialog is referenced by nothing once the
            // image is removed again, so it can go now.
            if let Err(error) = self.service.delete_background_image(&picked) {
                edgeterm_core::log_error!(
                    "EdgeTerm: could not delete unused background image {picked}: {error}"
                );
            }
        }
        self.settings.background_image = new_image;
        self.settings.background_opacity = draft.background_opacity;
        self.settings.background_fit = draft.background_fit;
        self.settings.normalize();
        self.save_settings();
        self.apply_settings_live_change(old_image, cx);
        self.dialog = None;
        self.focus_kind = FocusKind::Terminal;
        cx.notify();
    }

    /// Brings the running app in line with the settings after they were
    /// changed by an import, a reset or the Display Settings dialog: the old
    /// background image is released, the new one is loaded, the startup
    /// theme mirror is rewritten and open terminals pick up the scrollback
    /// limit.
    pub fn apply_settings_live_change(
        &mut self,
        old_image: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if old_image != self.settings.background_image
            && let Some(old) = old_image
            && let Err(error) = self.service.delete_background_image(&old)
        {
            edgeterm_core::log_error!("EdgeTerm: could not delete background image {old}: {error}");
        }
        if let Err(error) = self
            .service
            .save_startup_theme(crate::state::core_theme(self.settings.theme))
        {
            edgeterm_core::log_error!("EdgeTerm: could not save the startup theme: {error}");
        }
        self.background_image_path = self
            .settings
            .background_image
            .as_deref()
            .and_then(|name| self.service.background_image_path(name).ok())
            .filter(|path| Path::new(path).is_file());
        if self.settings.background_image.is_some() && self.background_image_path.is_none() {
            // The copy vanished from disk; clear the dangling setting instead
            // of rendering a broken path on every frame.
            if let Some(name) = self.settings.background_image.take()
                && let Err(error) = self.service.delete_background_image(&name)
            {
                edgeterm_core::log_error!(
                    "EdgeTerm: could not delete missing background image {name}: {error}"
                );
            }
            self.save_settings();
        }
        // Scrollback only feeds the parser when a session is built, so tell
        // every open terminal about the new limit now. Terminals with existing
        // history can only pick it up after being reopened.
        let scrollback = self.settings.terminal_scrollback as usize;
        let mut deferred = false;
        for session in self.sessions.values_mut() {
            if let Some(term) = session.term.as_mut() {
                deferred |= !term.set_scrollback_limit(scrollback);
            }
            if let Some(tmux) = session.tmux.as_mut() {
                deferred |= !tmux.set_scrollback_limit(scrollback);
            }
        }
        if deferred {
            self.toast(
                "Scrollback limit applies to new terminals; reopen a tab to change its history.",
            );
        }
        self.sync_controller_languages();
        self.refresh_terminal_sizes(cx);
        cx.notify();
    }

    /// Drops the display draft, deleting the background copy this dialog made.
    pub fn discard_display_draft(&mut self) {
        self.display_edit = None;
        if let Some(draft) = self.display_draft.take()
            && let Some(name) = draft.picked_image
            && Some(&name) != self.settings.background_image.as_ref()
            && let Err(error) = self.service.delete_background_image(&name)
        {
            edgeterm_core::log_error!(
                "EdgeTerm: could not delete background image {name}: {error}"
            );
        }
    }

    pub fn cancel_display_settings(&mut self, cx: &mut Context<Self>) {
        self.discard_display_draft();
        self.display_font_menu = None;
        self.dialog = None;
        self.focus_kind = FocusKind::Terminal;
        cx.notify();
    }

    pub fn reset_display_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.display_draft.as_mut() {
            draft.reset_defaults();
        }
        cx.notify();
    }

    pub fn adjust_display_panel_font(&mut self, delta: f32, cx: &mut Context<Self>) {
        if let Some(draft) = self.display_draft.as_mut() {
            draft.panel_font_size = (draft.panel_font_size + delta).clamp(
                crate::settings::PANEL_FONT_MIN,
                crate::settings::PANEL_FONT_MAX,
            );
        }
        cx.notify();
    }

    pub fn adjust_display_buffer_font(&mut self, delta: f32, cx: &mut Context<Self>) {
        if let Some(draft) = self.display_draft.as_mut() {
            draft.buffer_font_size = (draft.buffer_font_size + delta).clamp(
                crate::settings::BUFFER_FONT_MIN,
                crate::settings::BUFFER_FONT_MAX,
            );
        }
        cx.notify();
    }

    pub fn adjust_display_scrollback(&mut self, delta: i64, cx: &mut Context<Self>) {
        if let Some(draft) = self.display_draft.as_mut() {
            let next = draft.terminal_scrollback as i64 + delta;
            draft.terminal_scrollback =
                next.clamp(0, crate::settings::SCROLLBACK_MAX as i64) as u32;
        }
        cx.notify();
    }

    pub fn select_display_font_family(
        &mut self,
        panel: bool,
        family: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(draft) = self.display_draft.as_mut() {
            if panel {
                draft.panel_font_family = family;
            } else {
                draft.buffer_font_family = family;
            }
        }
        self.display_font_menu = None;
        self.display_edit = None;
        cx.notify();
    }

    pub fn set_display_cursor_style(&mut self, style: &str, cx: &mut Context<Self>) {
        if let Some(draft) = self.display_draft.as_mut() {
            draft.cursor_style = match style {
                "underline" | "bar" => style.to_string(),
                _ => "block".to_string(),
            };
        }
        cx.notify();
    }

    pub fn set_display_background_fit(&mut self, fit: &str, cx: &mut Context<Self>) {
        if let Some(draft) = self.display_draft.as_mut() {
            draft.background_fit = match fit {
                "contain" | "repeat" => fit.to_string(),
                _ => "cover".to_string(),
            };
        }
        cx.notify();
    }

    pub fn toggle_display_cursor_blink(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.display_draft.as_mut() {
            draft.cursor_blink = !draft.cursor_blink;
        }
        cx.notify();
    }

    pub fn adjust_display_opacity(&mut self, delta: i16, cx: &mut Context<Self>) {
        if let Some(draft) = self.display_draft.as_mut() {
            let next = draft.background_opacity as i16 + delta;
            draft.background_opacity = next.clamp(0, 100) as u8;
        }
        cx.notify();
    }

    pub fn remove_display_background(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.display_draft.as_mut() {
            draft.background_image.clear();
        }
        cx.notify();
    }

    // --- updates ------------------------------------------------------------

    pub fn start_update_check(&mut self, show_dialog: bool, cx: &mut Context<Self>) {
        if show_dialog {
            self.dialog = Some(Dialog::Update);
            self.focus_kind = FocusKind::Dialog;
        }
        if self.update_checking {
            cx.notify();
            return;
        }
        self.update_checking = true;
        self.update_state = crate::updater::UpdateState::Checking;
        if show_dialog {
            cx.notify();
        }
        let current = env!("CARGO_PKG_VERSION").to_string();
        let lang = self.lang().to_string();
        let handle = crate::state::runtime()
            .spawn_blocking(move || crate::updater::check_for_update(&lang, &current));
        cx.spawn(async move |this, cx| {
            let state = handle
                .await
                .unwrap_or_else(|_| crate::updater::UpdateState::Error {
                    message: "Update check failed".into(),
                });
            let _ = this.update(cx, |app, cx| {
                app.update_checking = false;
                let available = matches!(state, crate::updater::UpdateState::Available { .. });
                app.update_state = state;
                if matches!(app.dialog, Some(Dialog::Update)) || (available && app.dialog.is_none())
                {
                    app.dialog = Some(Dialog::Update);
                    app.focus_kind = FocusKind::Dialog;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Downloads the release asset and installs it, restarting when the
    /// running binary was replaced.
    pub fn install_update(&mut self, cx: &mut Context<Self>) {
        let crate::updater::UpdateState::Available { release, .. } = self.update_state.clone()
        else {
            return;
        };
        let Some(url) = release.download.clone() else {
            self.open_release_page(&release.url, cx);
            return;
        };
        let version = release.version.clone();
        self.update_state = crate::updater::UpdateState::Downloading {
            version: version.clone(),
            downloaded: 0,
            total: None,
        };
        cx.notify();
        enum Step {
            Progress(u64, Option<u64>),
            Installing,
            Done(Result<crate::updater::InstallOutcome, String>),
        }
        let (tx, rx) = async_channel::unbounded::<Step>();
        let thread_tx = tx.clone();
        let lang = self.lang().to_string();
        std::thread::spawn(move || {
            let progress_tx = thread_tx.clone();
            let downloaded = crate::updater::download(&lang, &url, &|downloaded, total| {
                let _ = progress_tx.try_send(Step::Progress(downloaded, total));
            });
            let result = match downloaded {
                Ok(path) => {
                    let _ = thread_tx.try_send(Step::Installing);
                    crate::updater::install(&lang, &path)
                }
                Err(error) => Err(error),
            };
            let _ = thread_tx.try_send(Step::Done(result));
        });
        let relaunch_lang = self.lang().to_string();
        cx.spawn(async move |this, cx| {
            while let Ok(step) = rx.recv().await {
                let mut relaunch = false;
                let done = matches!(step, Step::Done(_));
                let _ = this.update(cx, |app, cx| {
                    match step {
                        Step::Progress(downloaded, total) => {
                            app.update_state = crate::updater::UpdateState::Downloading {
                                version: version.clone(),
                                downloaded,
                                total,
                            };
                        }
                        Step::Installing => {
                            app.update_state = crate::updater::UpdateState::Installing {
                                version: version.clone(),
                            };
                        }
                        Step::Done(Ok(crate::updater::InstallOutcome::Replaced)) => relaunch = true,
                        Step::Done(Ok(crate::updater::InstallOutcome::Downloaded(path))) => {
                            app.update_state = crate::updater::UpdateState::Error {
                                message: app.tr_format(
                                    "Downloaded to {} — run the installer to update.",
                                    &[&path.display().to_string()],
                                ),
                            };
                        }
                        Step::Done(Err(message)) => {
                            app.update_state = crate::updater::UpdateState::Error { message };
                        }
                    }
                    cx.notify();
                });
                if relaunch {
                    if let Err(message) = crate::updater::relaunch(&relaunch_lang) {
                        let _ = this.update(cx, |app, cx| {
                            app.update_state = crate::updater::UpdateState::Error { message };
                            cx.notify();
                        });
                    }
                    break;
                }
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn open_release_page(&mut self, url: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.service.open_url(url) {
            self.toast(self.tr_args(
                "Cannot open browser: {error}",
                &[("error", &error.to_string())],
            ));
        }
        cx.notify();
    }

    // --- shortcuts ----------------------------------------------------------

    pub fn record_shortcut(&mut self, chord: KeyChord, cx: &mut Context<Self>) {
        let Some(Dialog::Shortcuts { recording, .. }) = self.dialog.as_mut() else {
            return;
        };
        let Some(id) = recording.clone() else {
            return;
        };
        if let Some(problem) = chord_problem(self.lang(), &chord) {
            if let Some(Dialog::Shortcuts { message, .. }) = self.dialog.as_mut() {
                *message = Some(problem);
            }
            cx.notify();
            return;
        }
        let draft = self
            .shortcuts_draft
            .get_or_insert_with(|| self.settings.shortcuts.clone());
        let taken = COMMANDS.iter().find_map(|cmd| {
            if cmd.id != id && draft.bindings.get(cmd.id).and_then(|v| v.as_ref()) == Some(&chord) {
                Some(cmd.label)
            } else {
                None
            }
        });
        for (other_id, value) in draft.bindings.iter_mut() {
            if other_id != &id && value.as_ref() == Some(&chord) {
                *value = None;
            }
        }
        draft.bindings.insert(id, Some(chord.clone()));
        let updated = match taken {
            Some(label) => self.tr_format("{} was taken from {}.", &[&chord.label(), label]),
            None => self.tr("Shortcut updated").to_string(),
        };
        if let Some(Dialog::Shortcuts {
            recording, message, ..
        }) = self.dialog.as_mut()
        {
            *recording = None;
            *message = Some(updated);
        }
        cx.notify();
    }

    pub fn start_shortcut_recording(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(Dialog::Shortcuts {
            recording, message, ..
        }) = self.dialog.as_mut()
        {
            // Clicking the row that is already recording stops recording.
            if recording.as_deref() == Some(id) {
                *recording = None;
                *message = None;
            } else {
                *recording = Some(id.to_string());
                *message = Some("Press the combination, or Esc to keep the current one.".into());
            }
        }
        cx.notify();
    }

    pub fn clear_shortcut(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(draft) = self.shortcuts_draft.as_mut() {
            draft.bindings.insert(id.to_string(), None);
        }
        if let Some(Dialog::Shortcuts { message, .. }) = self.dialog.as_mut() {
            *message = None;
        }
        cx.notify();
    }

    pub fn reset_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.shortcuts_draft = Some(crate::shortcuts::ShortcutTable::defaults());
        if let Some(Dialog::Shortcuts { message, .. }) = self.dialog.as_mut() {
            *message = None;
        }
        cx.notify();
    }

    // --- profiles and groups ------------------------------------------------

    pub fn edit_profile(&mut self, id: &str, cx: &mut Context<Self>) {
        let kind = self
            .profiles
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.kind)
            .unwrap_or(SessionKind::Ssh);
        self.open_session_dialog(Some(id), kind, None, cx);
    }

    pub fn duplicate_profile(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.service.duplicate_profile(id) {
            Ok(profile) => {
                self.refresh_profiles();
                // A copy usually differs in host or name, so open the editor on
                // it straight away, matching the React panel.
                self.open_session_dialog(Some(&profile.id), profile.kind, None, cx);
            }
            Err(error) => {
                self.toast(self.tr_args(
                    "Failed to duplicate session: {error}",
                    &[("error", &error.to_string())],
                ));
            }
        }
        cx.notify();
    }

    pub fn request_delete_profile(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(profile) = self.profiles.iter().find(|p| p.id == id).cloned() else {
            return;
        };
        self.sender_commands = self.service.list_sender_commands();
        let scoped_commands = crate::state::scoped_commands_for_profile(&self.sender_commands, id);
        let jump_name = profile.jump_profile_id.as_deref().and_then(|jump_id| {
            self.profiles
                .iter()
                .find(|p| !p.id.is_empty() && p.id == jump_id)
                .map(|p| p.name.clone())
        });
        let target = crate::state::profile_target(self.lang(), &profile, jump_name.as_deref());
        self.dialog = Some(Dialog::ConfirmDeleteProfile {
            id: id.to_string(),
            name: profile.name.clone(),
            kind: profile.kind,
            target,
            scoped_commands,
        });
        self.focus_kind = FocusKind::Dialog;
        cx.notify();
    }

    pub fn request_delete_group(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(group) = self.groups.iter().find(|g| g.id == id).cloned() else {
            return;
        };
        self.sender_commands = self.service.list_sender_commands();
        let (sessions, scoped_commands) = crate::state::delete_group_counts(
            &self.groups,
            &self.profiles,
            &self.sender_commands,
            id,
        );
        self.dialog = Some(Dialog::ConfirmDeleteGroup {
            id: id.to_string(),
            name: group.name,
            sessions,
            scoped_commands,
        });
        self.focus_kind = FocusKind::Dialog;
        cx.notify();
    }

    /// Expansion state of a Session tree node. Section headings start open;
    /// groups start closed so long server lists fold down to their folders.
    pub fn tree_node_open(&self, key: &str) -> bool {
        self.tree_open
            .get(key)
            .copied()
            .unwrap_or_else(|| key.starts_with("kind:"))
    }

    pub fn toggle_tree_node(&mut self, key: &str, cx: &mut Context<Self>) {
        let next = !self.tree_node_open(key);
        self.tree_open.insert(key.to_string(), next);
        cx.notify();
    }

    pub fn set_tree_node_open(&mut self, key: impl Into<String>, open: bool) {
        self.tree_open.insert(key.into(), open);
    }

    /// Makes a newly created group's section heading and every ancestor group
    /// visible (including its parent).
    pub fn expand_ancestors_for_group(&mut self, kind: SessionKind, parent_id: Option<&str>) {
        self.set_tree_node_open(
            format!(
                "kind:{}",
                crate::state::kind_key(crate::state::group_category(kind))
            ),
            true,
        );
        let mut cursor = parent_id.map(str::to_string);
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = cursor {
            if !seen.insert(id.clone()) {
                break;
            }
            self.set_tree_node_open(format!("group:{id}"), true);
            cursor = self
                .groups
                .iter()
                .find(|g| g.id == id)
                .and_then(|g| crate::state::effective_parent_id(&self.groups, g));
        }
    }

    pub fn move_profile_to_group(
        &mut self,
        id: &str,
        group_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut profile) = self.profiles.iter().find(|p| p.id == id).cloned() else {
            return;
        };
        if profile.group_id == group_id {
            return;
        }
        profile.group_id = group_id;
        match self.service.save_profile(profile) {
            Ok(_) => self.refresh_profiles(),
            Err(error) => self.toast(self.tr_args(
                "Failed to move session: {error}",
                &[("error", &error.to_string())],
            )),
        }
        cx.notify();
    }

    pub fn open_profile_by_id(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(profile) = self.profiles.iter().find(|p| p.id == id).cloned() {
            self.open_profile_in_active_pane(profile, cx);
        }
    }

    // --- settings -----------------------------------------------------------

    pub fn save_settings(&mut self) -> bool {
        match self.settings.save() {
            Ok(()) => true,
            Err(error) => {
                self.toast(self.tr_args(
                    "Could not save settings: {error}",
                    &[("error", &error.to_string())],
                ));
                false
            }
        }
    }

    pub fn set_language(&mut self, lang: &str, cx: &mut Context<Self>) {
        self.settings.ui_language = Some(crate::i18n::normalize_language(lang).to_string());
        self.sync_controller_languages();
        self.save_settings();
        cx.notify();
    }

    pub fn sync_controller_languages(&mut self) {
        let language = self.lang().to_string();
        for session in self.sessions.values() {
            session.xmodem.set_language(&language);
            session.zmodem.set_language(&language);
            if let Some(tmux) = session.tmux.as_ref() {
                tmux.set_language(&language);
            }
        }
    }

    pub fn request_reset_settings(&mut self, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::ConfirmResetSettings);
        self.focus_kind = FocusKind::Dialog;
        cx.notify();
    }
}
