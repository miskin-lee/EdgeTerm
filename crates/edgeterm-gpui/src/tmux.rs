//! tmux control-mode workspace controller, ported from `src/tmux.ts`.
//!
//! The base terminal still owns the transport; this controller watches its
//! byte stream for the DCS 1000p envelope, creates one `TerminalView` per
//! tmux pane, and keeps windows/layouts in sync with tmux notifications.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use async_channel::Sender;

use edgeterm_core::app::{AppService, runtime};

use crate::terminal::TerminalView;
use crate::tmux_client::{TmuxClient, send_tmux_bytes};
use crate::tmux_protocol::{
    TmuxDirection, TmuxLayout, TmuxPaneStream, TmuxStream, TmuxStreamEvents, parse_tmux_layout,
    tmux_bytes, tmux_id, tmux_leaves,
};

const WINDOW_FORMAT: &str = "#{window_id}\t#{window_active}\t#{window_visible_layout}\t#{window_layout}\t#{pane_id}\t#{q:window_name}";

const MODE_FORMAT: &str = "#{cursor_x},#{cursor_y},#{alternate_on},#{cursor_flag},#{insert_flag},#{keypad_cursor_flag},#{keypad_flag},#{mouse_standard_flag},#{mouse_button_flag},#{mouse_all_flag},#{mouse_utf8_flag},#{mouse_sgr_flag},#{bracket_paste_flag},#{scroll_region_upper},#{scroll_region_lower},#{wrap_flag},#{alternate_saved_x},#{alternate_saved_y},#{pane_width},#{pane_height}";

/// Pane state reported by `display-message`, in the order of `MODE_FORMAT`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct TmuxRestoreModes {
    cursor_x: u16,
    cursor_y: u16,
    alternate_on: bool,
    cursor_flag: bool,
    insert_flag: bool,
    keypad_cursor_flag: bool,
    keypad_flag: bool,
    mouse_standard_flag: bool,
    mouse_button_flag: bool,
    mouse_all_flag: bool,
    mouse_utf8_flag: bool,
    mouse_sgr_flag: bool,
    bracket_paste_flag: bool,
    scroll_region_upper: u16,
    scroll_region_lower: u16,
    wrap_flag: bool,
    alternate_saved_x: u16,
    alternate_saved_y: u16,
    pane_width: u16,
    pane_height: u16,
}

impl TmuxRestoreModes {
    fn parse(lines: &[Vec<u8>]) -> Option<Self> {
        let line = lines.first()?;
        let text = String::from_utf8_lossy(line);
        let values: Vec<i64> = text
            .trim()
            .split(',')
            .map(|part| part.trim().parse::<i64>().unwrap_or(0))
            .collect();
        if values.len() < 20 {
            return None;
        }
        let number = |index: usize| values[index].clamp(0, i64::from(u16::MAX)) as u16;
        let flag = |index: usize| values[index] != 0;
        Some(Self {
            cursor_x: number(0),
            cursor_y: number(1),
            alternate_on: flag(2),
            cursor_flag: flag(3),
            insert_flag: flag(4),
            keypad_cursor_flag: flag(5),
            keypad_flag: flag(6),
            mouse_standard_flag: flag(7),
            mouse_button_flag: flag(8),
            mouse_all_flag: flag(9),
            mouse_utf8_flag: flag(10),
            mouse_sgr_flag: flag(11),
            bracket_paste_flag: flag(12),
            scroll_region_upper: number(13),
            scroll_region_lower: number(14),
            wrap_flag: flag(15),
            alternate_saved_x: number(16),
            alternate_saved_y: number(17),
            pane_width: number(18),
            pane_height: number(19),
        })
    }
}

pub enum TmuxUiEvent {
    Output {
        pane: String,
        bytes: Vec<u8>,
    },
    Notify(String),
    Failure(String),
    Error(String),
    Windows(Vec<Vec<u8>>),
    Restored {
        pane: String,
        saved: Vec<Vec<u8>>,
        screen: Vec<Vec<u8>>,
        modes: Vec<Vec<u8>>,
        pending: Vec<Vec<u8>>,
    },
    Refresh,
}

pub struct TmuxPane {
    pub view: TerminalView,
    pub ready: bool,
    /// Selection inside this pane, in absolute buffer coordinates.
    pub selection: Option<crate::terminal::Selection>,
    /// Where the current selection drag started.
    pub drag_anchor: Option<(usize, u16)>,
    restoring: bool,
    stream: TmuxPaneStream,
}

pub struct TmuxWindow {
    pub id: String,
    pub name: String,
    pub layout: TmuxLayout,
    pub full_layout: TmuxLayout,
    pub active_pane: Option<String>,
}

pub struct TmuxSession {
    base_id: String,
    service: Arc<AppService>,
    encoding: Option<String>,
    scrollback: usize,
    event_tx: Sender<TmuxUiEvent>,
    language: crate::i18n::LanguageContext,
    stream: TmuxStream,
    client: Option<TmuxClient>,
    pub visible: bool,
    pub connected: bool,
    pub error: Option<String>,
    pub windows: Vec<TmuxWindow>,
    pub active_window: Option<String>,
    pub active_pane: Option<String>,
    pub panes: HashMap<String, TmuxPane>,
    removed_panes: Vec<String>,
    refresh_pending: bool,
    disposed: bool,
}

struct Collector<'a> {
    base_chunks: &'a mut Vec<Vec<u8>>,
    events: Vec<RawEvent>,
}

enum RawEvent {
    Start,
    Line(Vec<u8>),
    End,
    Error(String),
}

impl TmuxStreamEvents for Collector<'_> {
    fn data(&mut self, bytes: &[u8]) {
        self.base_chunks.push(bytes.to_vec());
    }
    fn start(&mut self) {
        self.events.push(RawEvent::Start);
    }
    fn line(&mut self, bytes: &[u8]) {
        self.events.push(RawEvent::Line(bytes.to_vec()));
    }
    fn end(&mut self) {
        self.events.push(RawEvent::End);
    }
    fn error(&mut self, message: &str) {
        self.events.push(RawEvent::Error(message.to_string()));
    }
}

impl TmuxSession {
    pub fn new(
        base_id: String,
        service: Arc<AppService>,
        encoding: Option<String>,
        scrollback: usize,
        event_tx: Sender<TmuxUiEvent>,
        language: &str,
    ) -> Self {
        Self {
            base_id,
            service,
            encoding,
            scrollback,
            event_tx,
            language: crate::i18n::LanguageContext::new(language),
            stream: TmuxStream::new(),
            client: None,
            visible: false,
            connected: false,
            error: None,
            windows: Vec::new(),
            active_window: None,
            active_pane: None,
            panes: HashMap::new(),
            removed_panes: Vec::new(),
            refresh_pending: false,
            disposed: false,
        }
    }

    /// Pane ids that disappeared since this was last called, so the UI can
    /// drop their cached bounds.
    pub fn take_removed_panes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.removed_panes)
    }

    /// Applies a new scrollback limit to existing pane views and to panes
    /// created later. Returns whether every existing pane adopted it.
    pub fn set_scrollback_limit(&mut self, scrollback: usize) -> bool {
        self.scrollback = scrollback.min(200_000);
        let mut applied = true;
        for pane in self.panes.values_mut() {
            applied &= pane.view.set_scrollback_limit(self.scrollback);
        }
        applied
    }

    pub fn set_language(&self, language: &str) {
        self.language.set(language);
    }

    fn error_text(&self, message: &str) -> String {
        let translated = self.language.t(message);
        if translated != message {
            translated
        } else {
            message.to_string()
        }
    }

    pub fn receive(&mut self, data: &[u8], base_chunks: &mut Vec<Vec<u8>>, transfer_active: bool) {
        if self.disposed {
            base_chunks.push(data.to_vec());
            return;
        }
        if !self.stream.active && transfer_active {
            base_chunks.push(data.to_vec());
            return;
        }
        let mut collector = Collector {
            base_chunks,
            events: Vec::new(),
        };
        self.stream.feed(data, &mut collector);
        let events = collector.events;
        for event in events {
            match event {
                RawEvent::Start => self.start(),
                RawEvent::Line(bytes) => {
                    if let Some(client) = &self.client {
                        client.line(&bytes);
                    }
                }
                RawEvent::End => self.end(),
                RawEvent::Error(message) => self.fail(message),
            }
        }
    }

    fn start(&mut self) {
        self.clear();
        self.visible = true;
        self.connected = true;
        self.error = None;
        let tx = self.event_tx.clone();
        let send = {
            let service = self.service.clone();
            let base_id = self.base_id.clone();
            Arc::new(move |line: String| {
                let service = service.clone();
                let base_id = base_id.clone();
                let future: crate::xmodem::BoxFuture<'static, Result<(), String>> =
                    Box::pin(async move {
                        service
                            .write_session_bytes(&base_id, line.into_bytes())
                            .await
                            .map_err(|error| error.to_string())
                    });
                future
            })
        };
        let output_tx = tx.clone();
        let output = Arc::new(move |pane: String, bytes: Vec<u8>| {
            let _ = output_tx.try_send(TmuxUiEvent::Output { pane, bytes });
        });
        let notify_tx = tx.clone();
        let notify = Arc::new(move |line: String| {
            let _ = notify_tx.try_send(TmuxUiEvent::Notify(line));
        });
        let failure_tx = tx.clone();
        let failure = Arc::new(move |message: String| {
            let _ = failure_tx.try_send(TmuxUiEvent::Failure(message));
        });
        self.client = Some(TmuxClient::new(send, output, notify, failure));
        self.schedule_refresh();
    }

    fn end(&mut self) {
        self.clear();
        self.visible = false;
        self.connected = false;
        self.error = None;
        self.windows.clear();
        self.active_window = None;
        self.active_pane = None;
        self.client = None;
    }

    fn clear(&mut self) {
        if let Some(client) = &self.client {
            client.stop(None);
        }
        self.removed_panes.extend(self.panes.keys().cloned());
        self.panes.clear();
        self.refresh_pending = false;
    }

    pub fn dispose(&mut self) {
        self.disposed = true;
        self.clear();
        self.stream.reset();
        self.visible = false;
    }

    pub fn disconnect(&mut self) {
        if let Some(client) = &self.client {
            client.stop(Some("Connection closed"));
        }
        self.connected = false;
    }

    fn fail(&mut self, message: String) {
        if let Some(client) = &self.client {
            client.stop(Some(&message));
        }
        self.error = Some(self.error_text(&message));
        self.connected = false;
    }

    fn schedule_refresh(&mut self) {
        if self.refresh_pending || self.disposed {
            return;
        }
        self.refresh_pending = true;
        let tx = self.event_tx.clone();
        runtime().spawn(async move {
            tokio::time::sleep(Duration::from_millis(25)).await;
            let _ = tx.try_send(TmuxUiEvent::Refresh);
        });
    }

    fn request_windows(&self) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.event_tx.clone();
        runtime().spawn(async move {
            match client
                .request(&format!("list-windows -F '{WINDOW_FORMAT}'"))
                .await
            {
                Ok(lines) => {
                    let _ = tx.try_send(TmuxUiEvent::Windows(lines));
                }
                Err(error) => {
                    let _ = tx.try_send(TmuxUiEvent::Error(error));
                }
            }
        });
    }

    fn request_restore(&mut self, pane: &str) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let history = self.scrollback.min(20_000);
        let tx = self.event_tx.clone();
        let pane_id = pane.to_string();
        runtime().spawn(async move {
            let commands = vec![
                format!("capture-pane -p -e -C -J -a -q -t {pane_id}"),
                format!("capture-pane -p -e -C -J -S -{history} -t {pane_id}"),
                format!("display-message -p -t {pane_id} '{MODE_FORMAT}'"),
                format!("capture-pane -p -P -C -t {pane_id}"),
            ];
            // One command list keeps live pane output from slipping between
            // the screen snapshots and the mode query.
            match client.batch(commands, None).await {
                Ok(mut groups) => {
                    let pending = groups.pop().unwrap_or_default();
                    let modes = groups.pop().unwrap_or_default();
                    let screen = groups.pop().unwrap_or_default();
                    let saved = groups.pop().unwrap_or_default();
                    let _ = tx.try_send(TmuxUiEvent::Restored {
                        pane: pane_id,
                        saved,
                        screen,
                        modes,
                        pending,
                    });
                }
                Err(error) => {
                    let _ = tx.try_send(TmuxUiEvent::Error(error));
                }
            }
        });
    }

    pub fn handle_event(&mut self, event: TmuxUiEvent) -> bool {
        match event {
            TmuxUiEvent::Output { pane, bytes } => {
                if let Some(entry) = self.panes.get_mut(&pane)
                    && entry.ready
                {
                    let filtered = entry.stream.feed(&bytes);
                    entry.view.process(&filtered);
                }
                true
            }
            TmuxUiEvent::Notify(line) => {
                self.notify(&line);
                true
            }
            TmuxUiEvent::Failure(message) => {
                self.error = Some(self.error_text(&message));
                self.connected = false;
                true
            }
            TmuxUiEvent::Error(message) => {
                self.error = Some(self.error_text(&message));
                true
            }
            TmuxUiEvent::Windows(lines) => {
                self.apply_windows(lines);
                true
            }
            TmuxUiEvent::Restored {
                pane,
                saved,
                screen,
                modes,
                pending,
            } => {
                if let Some(entry) = self.panes.get_mut(&pane) {
                    apply_restore(
                        &mut entry.view,
                        &saved,
                        &screen,
                        TmuxRestoreModes::parse(&modes),
                        &pending,
                        &mut entry.stream,
                    );
                    entry.ready = true;
                    entry.restoring = false;
                }
                true
            }
            TmuxUiEvent::Refresh => {
                self.refresh_pending = false;
                self.request_windows();
                true
            }
        }
    }

    fn notify(&mut self, line: &str) {
        if line.starts_with("%exit") {
            if let Some(client) = &self.client {
                client.stop(None);
            }
            self.connected = false;
            return;
        }
        if let Some(rest) = line.strip_prefix("%layout-change ") {
            let parts: Vec<&str> = rest.split_whitespace().collect();
            if parts.len() >= 3 {
                let window_id = parts[0];
                match (parse_tmux_layout(parts[1]), parse_tmux_layout(parts[2])) {
                    (Ok(full_layout), Ok(layout)) => {
                        if let Some(window) = self
                            .windows
                            .iter_mut()
                            .find(|window| window.id == window_id)
                        {
                            for leaf in tmux_leaves(&layout) {
                                if let Some(pane) = leaf.pane.as_deref()
                                    && let Some(entry) = self.panes.get_mut(pane)
                                {
                                    entry.view.resize(leaf.cols as u16, leaf.rows as u16);
                                }
                            }
                            window.full_layout = full_layout;
                            window.layout = layout;
                        }
                    }
                    (Err(error), _) | (_, Err(error)) => self.error = Some(self.error_text(&error)),
                }
            }
        } else if let Some(rest) = line.strip_prefix("%window-renamed ") {
            let mut parts = rest.splitn(2, ' ');
            if let (Some(window_id), Some(name)) = (parts.next(), parts.next())
                && let Some(window) = self.windows.iter_mut().find(|w| w.id == window_id)
            {
                window.name = name.to_string();
            }
        } else if let Some(rest) = line.strip_prefix("%window-pane-changed ") {
            let mut parts = rest.split_whitespace();
            if let (Some(window_id), Some(pane)) = (parts.next(), parts.next())
                && let Some(window) = self.windows.iter_mut().find(|w| w.id == window_id)
            {
                window.active_pane = Some(pane.to_string());
                if self.active_window.as_deref() == Some(window_id) {
                    self.active_pane = Some(pane.to_string());
                }
            }
        } else if let Some(rest) = line.strip_prefix("%session-window-changed ") {
            let parts: Vec<&str> = rest.split_whitespace().collect();
            if let Some(window_id) = parts.last() {
                self.active_window = Some((*window_id).to_string());
                self.active_pane = self
                    .windows
                    .iter()
                    .find(|window| window.id == *window_id)
                    .and_then(|window| window.active_pane.clone());
            }
        } else if let Some(message) = line.strip_prefix("%config-error ") {
            self.error = Some(self.error_text(message));
        }
        if line.starts_with("%window-")
            || line.starts_with("%session-")
            || line.starts_with("%sessions-changed")
            || line.starts_with("%layout-change")
            || line.starts_with("%pane-mode-changed")
        {
            self.schedule_refresh();
        }
    }

    fn apply_windows(&mut self, lines: Vec<Vec<u8>>) {
        let mut windows = Vec::new();
        let mut active_window = String::new();
        for line in lines {
            let text = String::from_utf8_lossy(&line);
            let fields: Vec<&str> = text.split('\t').collect();
            if fields.len() < 6 {
                continue;
            }
            let id = fields[0].to_string();
            let active_pane = fields[4].to_string();
            if tmux_id(&id, '@').is_err() || tmux_id(&active_pane, '%').is_err() {
                continue;
            }
            let Ok(layout) = parse_tmux_layout(fields[2]) else {
                continue;
            };
            let Ok(full_layout) = parse_tmux_layout(fields[3]) else {
                continue;
            };
            if fields[1] == "1" {
                active_window = id.clone();
            }
            let name = tmux_unescape_name(&fields[5..].join("\t"));
            windows.push(TmuxWindow {
                id,
                name,
                layout,
                full_layout,
                active_pane: Some(active_pane),
            });
        }
        if active_window.is_empty() {
            active_window = windows
                .first()
                .map(|window| window.id.clone())
                .unwrap_or_default();
        }
        let mut wanted = HashSet::new();
        for window in &windows {
            for leaf in tmux_leaves(&window.full_layout) {
                if let Some(pane) = &leaf.pane {
                    wanted.insert(pane.clone());
                }
            }
        }
        let removed: Vec<String> = self
            .panes
            .keys()
            .filter(|pane| !wanted.contains(*pane))
            .cloned()
            .collect();
        for pane in &removed {
            self.panes.remove(pane);
        }
        self.removed_panes.extend(removed);
        let mut to_restore = Vec::new();
        for window in &windows {
            let visible_leaves: HashMap<String, (u32, u32)> = tmux_leaves(&window.layout)
                .into_iter()
                .filter_map(|leaf| leaf.pane.clone().map(|pane| (pane, (leaf.cols, leaf.rows))))
                .collect();
            for full_leaf in tmux_leaves(&window.full_layout) {
                let Some(pane) = full_leaf.pane.clone() else {
                    continue;
                };
                let (cols, rows) = visible_leaves
                    .get(&pane)
                    .copied()
                    .unwrap_or((full_leaf.cols, full_leaf.rows));
                let mut needs_restore = false;
                if let Some(entry) = self.panes.get_mut(&pane) {
                    entry.view.resize(cols as u16, rows as u16);
                    if !entry.ready && !entry.restoring {
                        entry.restoring = true;
                        needs_restore = true;
                    }
                } else {
                    self.panes.insert(
                        pane.clone(),
                        TmuxPane {
                            view: TerminalView::new(
                                cols as u16,
                                rows as u16,
                                self.encoding.as_deref(),
                                self.scrollback,
                            ),
                            ready: false,
                            selection: None,
                            drag_anchor: None,
                            restoring: true,
                            stream: TmuxPaneStream::new(),
                        },
                    );
                    needs_restore = true;
                }
                if needs_restore {
                    to_restore.push(pane);
                }
            }
        }
        for pane in to_restore {
            self.request_restore(&pane);
        }
        let active = windows
            .iter()
            .find(|window| window.id == active_window)
            .and_then(|window| window.active_pane.clone());
        self.windows = windows;
        self.active_window = if active_window.is_empty() {
            None
        } else {
            Some(active_window)
        };
        self.active_pane = active;
        self.connected = true;
        self.error = None;
    }

    /// Asks tmux for the working directory of `pane`. The answer arrives on
    /// the returned channel, or `None` when tmux is not usable.
    pub fn request_pane_cwd(
        &self,
        pane: &str,
    ) -> Option<tokio::sync::oneshot::Receiver<Option<String>>> {
        let client = self.client.clone()?;
        if !self.connected || tmux_id(pane, '%').is_err() {
            return None;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let command = format!("display-message -p -t {pane} '#{{pane_current_path}}'");
        runtime().spawn(async move {
            let path = match client.request(&command).await {
                Ok(lines) => lines
                    .first()
                    .map(|line| String::from_utf8_lossy(line).trim().to_string())
                    .filter(|path| !path.is_empty()),
                Err(_) => None,
            };
            let _ = tx.send(path);
        });
        Some(rx)
    }

    pub fn write(&self, text: &str) -> bool {
        let Some(pane) = self.active_pane.clone() else {
            return false;
        };
        self.write_pane(&pane, text)
    }

    pub fn write_pane(&self, pane: &str, text: &str) -> bool {
        let Some(client) = self.client.clone() else {
            return false;
        };
        if !self.connected || !self.panes.contains_key(pane) {
            return false;
        }
        let bytes = text.as_bytes().to_vec();
        let pane = pane.to_string();
        let tx = self.event_tx.clone();
        runtime().spawn(async move {
            if let Err(error) = send_tmux_bytes(&client, &pane, &bytes).await {
                let _ = tx.try_send(TmuxUiEvent::Error(error));
            }
        });
        true
    }

    pub fn command(&self, command: &str) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let command = command.to_string();
        let tx = self.event_tx.clone();
        runtime().spawn(async move {
            if let Err(error) = client.request(&command).await {
                let _ = tx.try_send(TmuxUiEvent::Error(error));
            }
        });
    }

    pub fn select_window(&mut self, id: &str) {
        if let Some(window) = self.windows.iter().find(|window| window.id == id) {
            self.active_window = Some(id.to_string());
            self.active_pane = window.active_pane.clone();
        }
        if tmux_id(id, '@').is_ok() {
            self.command(&format!("select-window -t {id}"));
        }
    }

    pub fn select_pane(&mut self, id: &str) {
        if !self.panes.contains_key(id) {
            return;
        }
        self.active_pane = Some(id.to_string());
        if let Some(window_id) = self.active_window.clone()
            && let Some(window) = self.windows.iter_mut().find(|w| w.id == window_id)
        {
            window.active_pane = Some(id.to_string());
        }
        if tmux_id(id, '%').is_ok() {
            self.command(&format!("select-pane -t {id}"));
        }
    }

    pub fn new_window(&self) {
        self.command("new-window");
    }

    pub fn split(&self, right: bool) {
        let Some(pane) = self.active_pane.as_deref() else {
            return;
        };
        if tmux_id(pane, '%').is_err() {
            return;
        }
        self.command(&format!(
            "split-window {} -t {pane}",
            if right { "-h" } else { "-v" }
        ));
    }

    /// Kills a specific pane, used after the close confirmation.
    pub fn close_pane_of(&self, pane: &str) {
        if tmux_id(pane, '%').is_ok() {
            self.command(&format!("kill-pane -t {pane}"));
        }
    }

    pub fn detach(&self) {
        self.command("detach-client");
    }

    /// Nudges a pane by `cells` along the axis of the split it borders, the
    /// way dragging the divider between two panes does.
    pub fn resize_pane(&self, pane: &str, direction: TmuxDirection, cells: i32) {
        if cells == 0 {
            return;
        }
        let flag = match direction {
            TmuxDirection::Row => "-x",
            TmuxDirection::Column => "-y",
        };
        if let Ok(id) = tmux_id(pane, '%') {
            self.command(&format!("resize-pane -t {id} {flag} {cells}"));
        }
    }

    pub fn resize_window(&self, cols: u16, rows: u16) {
        let Some(window_id) = self.active_window.clone() else {
            return;
        };
        let Some(window) = self.windows.iter().find(|w| w.id == window_id) else {
            return;
        };
        let cols = (cols as u32).clamp(2, 1000);
        let rows = (rows as u32).clamp(2, 1000);
        if cols.abs_diff(window.layout.cols) <= 1 && rows.abs_diff(window.layout.rows) <= 1 {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.event_tx.clone();
        runtime().spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if let Err(error) = client
                .request(&format!("refresh-client -C {window_id}:{cols}x{rows}"))
                .await
            {
                let _ = tx.try_send(TmuxUiEvent::Error(error));
            }
        });
    }
}

/// Replays the captured screens and modes into a fresh pane view before live
/// output resumes: history, alternate screen, cursor, scroll region, mouse
/// reporting and bracketed paste all have to match the pane the user left.
fn apply_restore(
    view: &mut TerminalView,
    saved: &[Vec<u8>],
    screen: &[Vec<u8>],
    modes: Option<TmuxRestoreModes>,
    pending: &[Vec<u8>],
    stream: &mut TmuxPaneStream,
) {
    if let Some(modes) = modes
        && modes.pane_width > 0
        && modes.pane_height > 0
    {
        view.resize(modes.pane_width, modes.pane_height);
    }
    view.process(b"\x1bc");
    let write_lines = |view: &mut TerminalView, lines: &[Vec<u8>]| {
        let count = lines.len();
        for (index, line) in lines.iter().enumerate() {
            view.process(&tmux_bytes(line));
            if index + 1 < count {
                view.process(b"\r\n");
            }
        }
    };
    if let Some(modes) = modes
        && modes.alternate_on
    {
        write_lines(view, saved);
        let enter = format!(
            "\x1b[{};{}H\x1b[?1049h\x1b[H",
            u32::from(modes.alternate_saved_y) + 1,
            u32::from(modes.alternate_saved_x) + 1
        );
        view.process(enter.as_bytes());
    }
    write_lines(view, screen);
    if let Some(modes) = modes {
        let dec = |number: u32, enabled: bool| {
            format!("\x1b[?{number}{}", if enabled { 'h' } else { 'l' })
        };
        let mut sequence = String::from("\x1b[0m");
        sequence.push_str(&format!(
            "\x1b[{};{}r",
            u32::from(modes.scroll_region_upper) + 1,
            u32::from(modes.scroll_region_lower) + 1
        ));
        sequence.push_str(&format!(
            "\x1b[{};{}H",
            u32::from(modes.cursor_y) + 1,
            u32::from(modes.cursor_x) + 1
        ));
        sequence.push_str(&dec(25, modes.cursor_flag));
        sequence.push_str(&dec(1, modes.keypad_cursor_flag));
        sequence.push_str(&dec(7, modes.wrap_flag));
        sequence.push_str(if modes.keypad_flag { "\x1b=" } else { "\x1b>" });
        sequence.push_str(if modes.insert_flag {
            "\x1b[4h"
        } else {
            "\x1b[4l"
        });
        for (number, enabled) in [
            (1000, modes.mouse_standard_flag),
            (1002, modes.mouse_button_flag),
            (1003, modes.mouse_all_flag),
            (1005, modes.mouse_utf8_flag),
            (1006, modes.mouse_sgr_flag),
            (2004, modes.bracket_paste_flag),
        ] {
            sequence.push_str(&dec(number, enabled));
        }
        view.process(sequence.as_bytes());
    }
    for line in pending {
        let filtered = stream.feed(&tmux_bytes(line));
        view.process(&filtered);
    }
}

fn tmux_unescape_name(value: &str) -> String {
    let mut output = String::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                output.push(next);
            }
        } else {
            output.push(ch);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pane_modes_from_display_message() {
        let line = b"12,7,1,1,0,1,1,1,1,0,0,1,1,2,23,1,5,6,120,40".to_vec();
        let modes = TmuxRestoreModes::parse(&[line]).expect("modes");
        assert_eq!(modes.cursor_x, 12);
        assert_eq!(modes.cursor_y, 7);
        assert!(modes.alternate_on);
        assert!(modes.cursor_flag);
        assert!(!modes.insert_flag);
        assert!(modes.keypad_cursor_flag);
        assert!(modes.keypad_flag);
        assert!(modes.mouse_standard_flag);
        assert!(modes.mouse_button_flag);
        assert!(!modes.mouse_all_flag);
        assert!(modes.mouse_sgr_flag);
        assert!(modes.bracket_paste_flag);
        assert_eq!(modes.scroll_region_upper, 2);
        assert_eq!(modes.scroll_region_lower, 23);
        assert!(modes.wrap_flag);
        assert_eq!(modes.alternate_saved_x, 5);
        assert_eq!(modes.alternate_saved_y, 6);
        assert_eq!(modes.pane_width, 120);
        assert_eq!(modes.pane_height, 40);
        assert!(TmuxRestoreModes::parse(&[]).is_none());
        assert!(TmuxRestoreModes::parse(&[b"1,2,3".to_vec()]).is_none());
    }

    #[test]
    fn restore_replays_alt_screen_mouse_and_paste_modes() {
        let mut view = TerminalView::new(80, 24, None, 100);
        let mut stream = TmuxPaneStream::new();
        let modes =
            TmuxRestoreModes::parse(&[b"3,4,1,1,0,1,0,1,1,0,0,1,1,2,22,1,5,6,80,24".to_vec()]);
        apply_restore(
            &mut view,
            &[b"alternate".to_vec()],
            &[b"normal".to_vec()],
            modes,
            &[],
            &mut stream,
        );
        assert!(view.screen().alternate_screen());
        assert_eq!(view.screen().cursor_position(), (4, 3));
        assert_ne!(
            view.screen().mouse_protocol_mode(),
            vt100::MouseProtocolMode::None
        );
        assert_eq!(
            view.screen().mouse_protocol_encoding(),
            vt100::MouseProtocolEncoding::Sgr
        );
        assert!(view.screen().bracketed_paste());
        assert!(view.screen().application_cursor());
    }
}
