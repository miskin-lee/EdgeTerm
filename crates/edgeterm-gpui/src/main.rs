// Release builds are GUI apps: without the Windows subsystem attribute the
// executable opens a console window before the first frame. Debug builds keep
// the console so `eprintln!` diagnostics remain visible during development.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod ai_tools;
mod crash_report;
mod dialogs;
mod file_icons;
mod file_selection;
mod files;
mod find;
mod history;
mod i18n;
mod ime;
mod interaction;
mod layout;
mod monitor;
mod osc52;
mod panel_dock;
mod remote_edit;
mod semantic;
mod sender;
mod serialx;
mod settings;
mod shortcuts;
mod state;
mod terminal;
mod terminal_prompt;
mod theme;
mod tmux;
mod tmux_client;
mod tmux_protocol;
mod transfer;
mod ui;
mod ui_dialogs;
mod ui_dock;
mod ui_files;
mod ui_sender;
mod ui_settings;
mod ui_terminal;
mod updater;
mod xmodem;
mod zmodem;

use gpui::prelude::*;
use gpui::{
    App, Bounds, TitlebarOptions, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowOptions, px, size,
};
use gpui_platform::application;

use crate::settings::Settings;
use crate::state::{ConnState, Dialog, EdgeTermApp, FocusKind};
use edgeterm_core::app::AppService;

fn main() {
    crash_report::install_panic_hook();
    edgeterm_core::logging::install();
    let (service, events) = AppService::new();
    let settings = Settings::load();
    let remembered_window = service.startup_window();

    application()
        .with_assets(file_icons::IconAssets)
        .run(move |cx: &mut App| {
            let service = service.clone();
            let events = events.clone();
            let settings = settings.clone();
            let (width, height, maximized) = remembered_window
                .map(|geometry| {
                    (
                        geometry.width.max(800) as f32,
                        geometry.height.max(500) as f32,
                        geometry.maximized,
                    )
                })
                .unwrap_or((1300.0, 820.0, false));
            let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
            let window_bounds = if maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            };
            let options = WindowOptions {
                window_bounds: Some(window_bounds),
                window_min_size: Some(size(px(800.0), px(500.0))),
                window_background: WindowBackgroundAppearance::Opaque,
                focus: true,
                show: true,
                app_id: Some("edgeterm".into()),
                // The app draws its own title bar and window buttons. Windows
                // hides the system title bar only when `appears_transparent` is
                // set; Linux reads `window_decorations`; macOS keeps its native
                // frame and traffic lights.
                titlebar: Some(TitlebarOptions {
                    title: Some("EdgeTerm".into()),
                    appears_transparent: !cfg!(target_os = "macos"),
                    traffic_light_position: None,
                }),
                window_decorations: if cfg!(target_os = "macos") {
                    None
                } else {
                    Some(WindowDecorations::Client)
                },
                ..Default::default()
            };
            cx.open_window(options, move |window, cx| {
                let entity = cx.new(|cx| {
                    EdgeTermApp::new(
                        service.clone(),
                        events.clone(),
                        settings.clone(),
                        window,
                        cx,
                    )
                });
                let focus = entity.read(cx).focus.clone();
                window.focus(&focus, cx);
                window.set_window_title("EdgeTerm");

                let weak = entity.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    let weak = weak.clone();
                    let blocked = weak
                        .update(cx, |app, cx| {
                            let active = app.sessions.values().any(|session| {
                                matches!(
                                    session.state,
                                    ConnState::Connected | ConnState::Connecting
                                )
                            });
                            if !app.quitting && app.settings.quit_confirm && active {
                                app.dialog = Some(Dialog::ConfirmQuit);
                                app.focus_kind = FocusKind::Dialog;
                                cx.notify();
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false);
                    if !blocked {
                        // Flush queued background writes before the process exits.
                        if weak
                            .update(cx, |app, _| {
                                app.persist_window_geometry(window);
                                app.service.store.flush();
                            })
                            .is_err()
                        {
                            edgeterm_core::log_error!(
                                "EdgeTerm: could not flush queued writes before the window closed"
                            );
                        }
                        crate::settings::Settings::flush();
                    }
                    !blocked
                });
                entity
            })
            .detach();
            cx.activate(true);
        });
}
