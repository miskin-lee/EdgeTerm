//! Sender pane: sending text to one or all sessions, saved command tags,
//! scoping, pagination and timed repeats.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{Context, KeyDownEvent};

use edgeterm_core::model::{CommandScope, LineEnding, SavedCommand};

use crate::state::{
    ConnState, Dialog, EdgeTermApp, FocusKind, InputAction, InputField, SENDER_COLOR_NAMES,
    ScheduleState, SenderUi, line_ending_label, line_ending_suffix,
};
use crate::terminal_prompt::is_input_prompt;

pub const SENDER_PAGE_SIZE: usize = 24;
const LINE_GAP_MS: u64 = 100;
const LINE_TIMEOUT_MS: u64 = 30_000;

#[derive(Clone)]
struct PromptSignature {
    abs_row: usize,
    prompt: String,
    recognized: bool,
}

struct SenderSequenceResult {
    id: String,
    error: Option<String>,
}

/// Splits command text into per-line send units, each with the selected line ending; blank lines are kept.
pub fn sender_units(text: &str, ending: LineEnding) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let suffix = line_ending_suffix(ending);
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\n' {
            let end = if index > start && bytes[index - 1] == b'\r' {
                index - 1
            } else {
                index
            };
            lines.push(&text[start..end]);
            index += 1;
            start = index;
        } else {
            index += 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
        .into_iter()
        .map(|line| format!("{line}{suffix}"))
        .collect()
}

fn first_sender_line(text: &str) -> String {
    text.lines()
        .map(|line| line.trim())
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_string()
}

/// Name of a scope's level, remembered so the next save starts there.
fn scope_level(scope: &CommandScope) -> &'static str {
    match scope {
        CommandScope::Profile { .. } => "profile",
        CommandScope::Group { .. } => "group",
        CommandScope::Kind { .. } => "kind",
        CommandScope::Global => "global",
    }
}

impl EdgeTermApp {
    // --- targets and sending ------------------------------------------------

    pub fn sender_targets(&self, all: bool) -> Vec<String> {
        if all {
            self.sessions
                .values()
                .filter(|session| {
                    session.state == ConnState::Connected && !session.is_file_session()
                })
                .map(|session| session.id.clone())
                .collect()
        } else {
            self.active_session_id()
                .filter(|id| {
                    self.sessions
                        .get(id)
                        .map(|s| s.state == ConnState::Connected && !s.is_file_session())
                        .unwrap_or(false)
                })
                .into_iter()
                .collect()
        }
    }

    fn sender_prompt_signature(&mut self, session_id: &str) -> Option<PromptSignature> {
        let session = self.sessions.get_mut(session_id)?;
        if session.ai_session || session.is_transfer_active() {
            return None;
        }
        let term = session.term.as_mut()?;
        let line = term.cursor_line_text()?;
        if line.trim().is_empty() {
            return None;
        }
        let (scrollback_len, _) = term.buffer_metrics();
        let (row, _) = term.screen().cursor_position();
        Some(PromptSignature {
            abs_row: scrollback_len + row as usize,
            recognized: is_input_prompt(&line),
            prompt: line,
        })
    }

    fn sender_prompt_returned(&mut self, session_id: &str, sig: &PromptSignature) -> bool {
        let Some(session) = self.sessions.get_mut(session_id) else {
            return true;
        };
        if matches!(session.state, ConnState::Closed | ConnState::Error) {
            return true;
        }
        let Some(term) = session.term.as_mut() else {
            return true;
        };
        let (scrollback_len, _) = term.buffer_metrics();
        let (row, _) = term.screen().cursor_position();
        if scrollback_len + row as usize <= sig.abs_row {
            return false;
        }
        let Some(current) = term.cursor_line_text() else {
            return false;
        };
        let same = !sig.prompt.trim().is_empty() && current.starts_with(&sig.prompt);
        let known = sig.recognized && is_input_prompt(&current);
        same || known
    }

    fn sender_write_unit(
        &mut self,
        session_id: &str,
        unit: &str,
        ending: LineEnding,
        cx: &mut Context<Self>,
    ) -> Result<Option<PromptSignature>, String> {
        let (tracked, ai) = {
            let Some(session) = self.sessions.get_mut(session_id) else {
                return Err("Session closed".into());
            };
            if session.state != ConnState::Connected {
                return Err("Session is not connected".into());
            }
            let ai = session.ai_session;
            let tracked = if ending != LineEnding::None && !ai && !session.is_transfer_active() {
                let sig = session.term.as_mut().and_then(|term| {
                    let line = term.cursor_line_text()?;
                    if line.trim().is_empty() {
                        return None;
                    }
                    let (scrollback_len, _) = term.buffer_metrics();
                    let (row, _) = term.screen().cursor_position();
                    Some(PromptSignature {
                        abs_row: scrollback_len + row as usize,
                        recognized: is_input_prompt(&line),
                        prompt: line,
                    })
                });
                if sig.is_some() {
                    session.begin_command(None);
                }
                sig
            } else {
                None
            };
            (tracked, ai)
        };
        if ai && ending != LineEnding::None {
            self.note_ai_activity(session_id, cx);
        }
        if !self.write_session_input(session_id, unit) {
            if tracked.is_some()
                && let Some(session) = self.sessions.get_mut(session_id)
            {
                session.clear_activity();
            }
            return Err("Session is not connected".into());
        }
        Ok(tracked)
    }

    fn prepare_sender_batch(&mut self, targets: &[String]) -> (Vec<String>, Vec<String>) {
        let mut sent = Vec::new();
        let mut skipped = Vec::new();
        for id in targets {
            let eligible = self.sessions.get(id).is_some_and(|session| {
                session.state == ConnState::Connected
                    && !session.is_file_session()
                    && !session.is_transfer_active()
            });
            if eligible && !self.sender.busy.contains(id) {
                self.sender.busy.insert(id.clone());
                sent.push(id.clone());
            } else {
                skipped.push(id.clone());
            }
        }
        (sent, skipped)
    }

    fn spawn_sender_sequences(
        &mut self,
        sent: &[String],
        units: Vec<String>,
        ending: LineEnding,
        stop: Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) -> async_channel::Receiver<SenderSequenceResult> {
        let (done_tx, done_rx) = async_channel::unbounded();
        for id in sent {
            let id = id.clone();
            let units = units.clone();
            let stop = stop.clone();
            let tx = done_tx.clone();
            cx.spawn(async move |this, cx| {
                let mut error = None;
                for (index, unit) in units.iter().enumerate() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let step = this
                        .update(cx, |app, cx| app.sender_write_unit(&id, unit, ending, cx))
                        .unwrap_or_else(|_| Err("Session closed".to_string()));
                    let tracked = match step {
                        Ok(tracked) => tracked,
                        Err(err) => {
                            error = Some(err);
                            break;
                        }
                    };
                    if index + 1 == units.len() {
                        break;
                    }
                    if let Some(sig) = tracked {
                        let deadline = Instant::now() + Duration::from_millis(LINE_TIMEOUT_MS);
                        loop {
                            if stop.load(Ordering::SeqCst) {
                                break;
                            }
                            let done = this
                                .update(cx, |app, _| app.sender_prompt_returned(&id, &sig))
                                .unwrap_or(true);
                            if done || Instant::now() >= deadline {
                                break;
                            }
                            cx.background_executor()
                                .timer(Duration::from_millis(25))
                                .await;
                        }
                    } else {
                        let deadline = Instant::now() + Duration::from_millis(LINE_GAP_MS);
                        loop {
                            if stop.load(Ordering::SeqCst) {
                                break;
                            }
                            let now = Instant::now();
                            if now >= deadline {
                                break;
                            }
                            let wait = (deadline - now).min(Duration::from_millis(25));
                            cx.background_executor().timer(wait).await;
                        }
                    }
                }
                let _ = this.update(cx, |app, cx| {
                    app.sender.busy.remove(&id);
                    cx.notify();
                });
                let _ = tx.send(SenderSequenceResult { id, error }).await;
            })
            .detach();
        }
        drop(done_tx);
        done_rx
    }

    fn finish_manual_sender_batch(
        &mut self,
        order: &[String],
        results: Vec<SenderSequenceResult>,
        text: &str,
        token: u64,
        stop: &AtomicBool,
        cx: &mut Context<Self>,
    ) {
        let mut by_id: HashMap<&str, &SenderSequenceResult> = HashMap::new();
        for result in &results {
            by_id.insert(result.id.as_str(), result);
        }
        let first_error = order
            .iter()
            .filter_map(|id| by_id.get(id.as_str()))
            .find_map(|result| result.error.clone());
        if self.sender.send_token == token {
            self.sender.sending = false;
            if !stop.load(Ordering::SeqCst) {
                self.sender.error = first_error;
            }
        }
        if results.iter().any(|result| result.error.is_none())
            && let Some(session) = self.active_session()
        {
            let _ = self
                .service
                .record_command(text, &session.profile.address());
        }
        cx.notify();
    }

    fn start_manual_sender_send(
        &mut self,
        text: String,
        ending: LineEnding,
        cx: &mut Context<Self>,
    ) {
        if self.sender.sending {
            return;
        }
        let units = sender_units(&text, ending);
        if units.is_empty() {
            return;
        }
        let all = self.sender.target_all;
        let targets = self.sender_targets(all);
        if targets.is_empty() {
            self.sender.error = Some("No connected session to send to".into());
            cx.notify();
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.sender.send_token = self.sender.send_token.wrapping_add(1);
        let token = self.sender.send_token;
        self.sender.send_stop = stop.clone();
        self.sender.sending = true;
        self.sender.error = None;
        let (sent, skipped) = self.prepare_sender_batch(&targets);
        if sent.is_empty() {
            self.sender.sending = false;
            self.sender.error = Some(if skipped.is_empty() {
                "No connected session to send to".into()
            } else {
                "Target sessions are busy".into()
            });
            cx.notify();
            return;
        }
        let rx = self.spawn_sender_sequences(&sent, units, ending, stop.clone(), cx);
        let order = sent;
        cx.spawn(async move |this, cx| {
            let mut results = Vec::new();
            while let Ok(result) = rx.recv().await {
                results.push(result);
            }
            let _ = this.update(cx, |app, cx| {
                app.finish_manual_sender_batch(&order, results, &text, token, &stop, cx);
            });
        })
        .detach();
        cx.notify();
    }

    pub fn send_sender_text(&mut self, cx: &mut Context<Self>) {
        let text = self.sender.input.value.clone();
        if text.is_empty() {
            return;
        }
        let ending = self.sender.ending;
        self.start_manual_sender_send(text, ending, cx);
    }

    pub fn send_saved_command(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(command) = self
            .sender_commands
            .iter()
            .find(|command| command.id == id)
            .cloned()
        else {
            return;
        };
        if self.sender.more_open {
            self.sender.more_open = false;
            self.sender.search.clear();
            self.sender.page = 0;
            if self.focus_kind == FocusKind::SenderSearch {
                self.focus_kind = FocusKind::Terminal;
            }
        }
        self.start_manual_sender_send(command.text, command.ending, cx);
    }

    pub fn stop_sender_sending(&mut self, cx: &mut Context<Self>) {
        self.sender.send_stop.store(true, Ordering::SeqCst);
        self.sender.send_token = self.sender.send_token.wrapping_add(1);
        self.sender.sending = false;
        self.sender.error = Some("Stopped".into());
        cx.notify();
    }

    pub fn stop_sender_schedule(&mut self, cx: &mut Context<Self>) {
        if let Some(stop) = self.sender.schedule_stop.take() {
            stop.store(true, Ordering::SeqCst);
        }
        self.sender.schedule = None;
        self.sender.error = Some("Stopped".into());
        cx.notify();
    }

    pub fn toggle_sender_target(&mut self, cx: &mut Context<Self>) {
        self.sender.target_all = !self.sender.target_all;
        cx.notify();
    }

    pub fn cycle_sender_ending(&mut self, cx: &mut Context<Self>) {
        self.sender.ending = match self.sender.ending {
            LineEnding::Lf => LineEnding::Crlf,
            LineEnding::Crlf => LineEnding::None,
            LineEnding::None => LineEnding::Lf,
        };
        cx.notify();
    }

    pub fn cycle_sender_color(&mut self, cx: &mut Context<Self>) {
        let current = self.sender.color.clone();
        let mut options: Vec<Option<String>> = vec![None];
        options.extend(
            SENDER_COLOR_NAMES
                .iter()
                .map(|name| Some((*name).to_string())),
        );
        let idx = options.iter().position(|o| *o == current).unwrap_or(0);
        self.sender.color = options[(idx + 1) % options.len()].clone();
        cx.notify();
    }

    // --- scope and library --------------------------------------------------

    fn scope_chain(&self) -> Vec<CommandScope> {
        let Some(session) = self.active_session() else {
            return vec![CommandScope::Global];
        };
        let mut chain = vec![
            CommandScope::Global,
            CommandScope::Kind {
                kind: session.profile.kind,
            },
        ];
        let profile = if session.profile.id.is_empty() {
            None
        } else {
            self.profiles
                .iter()
                .find(|profile| profile.id == session.profile.id)
                .or(Some(&session.profile))
        };
        if let Some(profile) = profile {
            let mut lineage = Vec::new();
            let mut seen = HashSet::new();
            let mut current = profile.group_id.clone();
            while let Some(id) = current {
                if !seen.insert(id.clone()) {
                    break;
                }
                lineage.push(CommandScope::Group { id: id.clone() });
                current = self
                    .groups
                    .iter()
                    .find(|group| group.id == id)
                    .and_then(|group| group.parent_id.clone());
            }
            lineage.reverse();
            chain.extend(lineage);
            chain.push(CommandScope::Profile {
                id: profile.id.clone(),
            });
        }
        chain
    }

    fn scope_matches(&self, scope: &CommandScope) -> bool {
        self.scope_chain()
            .iter()
            .any(|candidate| candidate == scope)
    }

    fn sender_command_matches(&self, command: &SavedCommand, search: &str) -> bool {
        self.scope_matches(&command.scope)
            && (search.is_empty()
                || command.name.to_lowercase().contains(search)
                || command.text.to_lowercase().contains(search))
    }

    pub fn sender_search_results(&self) -> Vec<SavedCommand> {
        let search = self.sender.search.value.to_lowercase();
        let mut commands: Vec<SavedCommand> = self
            .sender_commands
            .iter()
            .filter(|command| self.sender_command_matches(command, &search))
            .cloned()
            .collect();
        commands.sort_by_key(|a| a.name.to_lowercase());
        commands
    }

    pub fn visible_sender_commands(&self) -> Vec<SavedCommand> {
        let start = self.sender.page * SENDER_PAGE_SIZE;
        self.sender_search_results()
            .into_iter()
            .skip(start)
            .take(SENDER_PAGE_SIZE)
            .collect()
    }

    pub fn sender_page_count(&self) -> usize {
        let total = self.sender_search_results().len();
        total.div_ceil(SENDER_PAGE_SIZE).max(1)
    }

    pub fn sender_next_page(&mut self, cx: &mut Context<Self>) {
        let pages = self.sender_page_count();
        if pages > 0 {
            self.sender.page = (self.sender.page + 1) % pages;
        }
        cx.notify();
    }

    pub fn sender_prev_page(&mut self, cx: &mut Context<Self>) {
        let pages = self.sender_page_count();
        if pages > 0 {
            self.sender.page = (self.sender.page + pages - 1) % pages;
        }
        cx.notify();
    }

    pub fn sender_scope_choices(&self) -> Vec<(CommandScope, String)> {
        self.scope_chain()
            .into_iter()
            .map(|scope| {
                let label = self.sender_scope_label_for(&scope);
                (scope, label)
            })
            .collect()
    }

    pub fn sender_scope_label_for(&self, scope: &CommandScope) -> String {
        match scope {
            CommandScope::Global => self.tr("Everywhere").to_string(),
            CommandScope::Kind { kind } => self.tr(crate::state::kind_label(*kind)).to_string(),
            CommandScope::Group { id } => {
                let mut parts = Vec::new();
                let mut seen = HashSet::new();
                let mut current = Some(id.clone());
                while let Some(group_id) = current {
                    if !seen.insert(group_id.clone()) {
                        break;
                    }
                    if let Some(group) = self.groups.iter().find(|group| group.id == group_id) {
                        parts.push(group.name.clone());
                        current = group.parent_id.clone();
                    } else {
                        break;
                    }
                }
                parts.reverse();
                if parts.is_empty() {
                    id.clone()
                } else {
                    self.tr("Group “{path}”")
                        .replace("{path}", &parts.join(" / "))
                }
            }
            CommandScope::Profile { id } => {
                let name = self
                    .profiles
                    .iter()
                    .find(|profile| profile.id == *id)
                    .map(|profile| profile.name.clone())
                    .or_else(|| {
                        self.sessions
                            .values()
                            .find(|session| session.profile.id == *id)
                            .map(|session| session.profile.name.clone())
                    })
                    .unwrap_or_else(|| id.clone());
                self.tr("Session “{name}”").replace("{name}", &name)
            }
        }
    }

    pub fn sender_scope_cycle(&mut self, cx: &mut Context<Self>) {
        let options: Vec<CommandScope> = self
            .sender_scope_choices()
            .into_iter()
            .map(|(scope, _)| scope)
            .collect();
        if options.is_empty() {
            return;
        }
        let idx = options
            .iter()
            .position(|scope| *scope == self.sender.scope)
            .unwrap_or(0);
        self.sender.scope = options[(idx + 1) % options.len()].clone();
        cx.notify();
    }

    pub fn open_sender_save_menu(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        use crate::state::{ContextAction, ContextItem, ContextMark, ContextMenu};
        let current = self.sender.scope.clone();
        let items = self
            .sender_scope_choices()
            .into_iter()
            .map(|(scope, label)| ContextItem {
                label,
                shortcut: None,
                disabled: false,
                action: ContextAction::SenderSaveWithScope(scope.clone()),
                separator: false,
                checked: Some(scope == current),
                mark: Some(ContextMark::Radio),
                children: Vec::new(),
                indent: 0,
            })
            .collect();
        self.context_menu = Some(ContextMenu { x, y, items });
        cx.notify();
    }

    pub fn save_sender_command(&mut self, cx: &mut Context<Self>) {
        let scope = self.sender.scope.clone();
        self.save_sender_command_with_scope(scope, cx);
    }

    pub fn save_sender_command_with_scope(&mut self, scope: CommandScope, cx: &mut Context<Self>) {
        let text = self.sender.input.value.clone();
        if text.trim().is_empty() {
            self.sender.error = Some("Enter the command text first".into());
            cx.notify();
            return;
        }
        let mut name = self.sender.name.value.trim().replace(['\r', '\n'], "");
        if name.is_empty() {
            name = first_sender_line(&text);
        }
        if name.is_empty() {
            self.sender.error = Some("Give the command a name".into());
            cx.notify();
            return;
        }
        name = name.chars().take(80).collect();
        if self.sender.editing_id.is_none() && self.sender_commands.len() >= 1000 {
            self.sender.error = Some("Saved command limit reached (1000)".into());
            cx.notify();
            return;
        }
        let command = SavedCommand {
            id: self.sender.editing_id.clone().unwrap_or_default(),
            name,
            text,
            ending: self.sender.ending,
            scope: scope.clone(),
            color: self.sender.color.clone(),
        };
        self.settings.sender_save_level = scope_level(&scope).to_string();
        self.save_settings();
        match self.service.save_sender_command(command) {
            Ok(saved) => {
                self.refresh_sender_commands();
                self.sender.name.clear();
                self.sender.editing_id = None;
                self.sender.scope = scope;
                self.sender.error = None;
                self.toast(self.tr_format("Saved command \"{}\"", &[&saved.name]));
            }
            Err(error) => self.sender.error = Some(error.to_string()),
        }
        cx.notify();
    }

    pub fn cancel_sender_edit(&mut self, cx: &mut Context<Self>) {
        self.sender.editing_id = None;
        self.sender.error = None;
        match self.sender.draft.take() {
            Some(draft) => {
                self.sender.input = draft.input;
                self.sender.name = draft.name;
                self.sender.ending = draft.ending;
                self.sender.color = draft.color;
                self.sender.scope = draft.scope;
            }
            None => {
                self.sender.name.clear();
                self.sender.input.clear();
            }
        }
        cx.notify();
    }

    pub fn repeat_saved_command(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(command) = self
            .sender_commands
            .iter()
            .find(|command| command.id == id)
            .cloned()
        else {
            return;
        };
        // Start right away with the remembered interval; the dialog stays
        // reachable from "Repeat…" for changing it.
        self.sender.input = crate::state::EditableText::new(command.text);
        self.sender.ending = command.ending;
        let every = self.settings.sender_repeat_every.max(1);
        let times = self.settings.sender_repeat_times;
        self.start_sender_schedule(every, times, cx);
    }

    pub fn open_sender_more(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        self.sender.more_open = true;
        self.sender.more_anchor = (x, y);
        self.sender.search.clear();
        self.sender.page = 0;
        self.focus_kind = FocusKind::SenderSearch;
        cx.notify();
    }

    pub fn close_sender_more(&mut self, cx: &mut Context<Self>) {
        self.sender.more_open = false;
        self.sender.search.clear();
        self.sender.page = 0;
        if self.focus_kind == FocusKind::SenderSearch {
            self.focus_kind = FocusKind::Terminal;
        }
        cx.notify();
    }

    pub fn edit_saved_command(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(command) = self
            .sender_commands
            .iter()
            .find(|command| command.id == id)
            .cloned()
        else {
            return;
        };
        self.sender.draft = Some(crate::state::SenderDraft {
            input: self.sender.input.clone(),
            name: self.sender.name.clone(),
            ending: self.sender.ending,
            color: self.sender.color.clone(),
            scope: self.sender.scope.clone(),
            editing_id: self.sender.editing_id.clone(),
        });
        self.sender.editing_id = Some(command.id.clone());
        self.sender.name = crate::state::EditableText::new(command.name);
        self.sender.input = crate::state::EditableText::new(command.text);
        self.sender.ending = command.ending;
        self.sender.color = command.color.clone();
        self.sender.scope = command.scope.clone();
        self.sender.error = None;
        self.focus_kind = FocusKind::SenderName;
        cx.notify();
    }

    pub fn delete_saved_command(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.service.delete_sender_command(id) {
            Ok(()) => {
                if self.sender.editing_id.as_deref() == Some(id) {
                    self.sender.editing_id = None;
                    self.sender.name.clear();
                }
                self.refresh_sender_commands();
                self.toast("Command deleted");
            }
            Err(error) => self.toast(self.tr_args(
                "Could not delete command: {error}",
                &[("error", &error.to_string())],
            )),
        }
        cx.notify();
    }

    pub fn set_saved_command_color(
        &mut self,
        id: &str,
        color: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut command) = self
            .sender_commands
            .iter()
            .find(|command| command.id == id)
            .cloned()
        else {
            return;
        };
        command.color = color;
        if let Err(error) = self.service.save_sender_command(command) {
            self.toast(self.tr_args(
                "Could not tint command: {error}",
                &[("error", &error.to_string())],
            ));
        } else {
            self.refresh_sender_commands();
        }
        cx.notify();
    }

    pub fn set_saved_command_ending(
        &mut self,
        id: &str,
        ending: LineEnding,
        cx: &mut Context<Self>,
    ) {
        let Some(mut command) = self
            .sender_commands
            .iter()
            .find(|command| command.id == id)
            .cloned()
        else {
            return;
        };
        command.ending = ending;
        if let Err(error) = self.service.save_sender_command(command) {
            self.toast(self.tr_args(
                "Could not change line ending: {error}",
                &[("error", &error.to_string())],
            ));
        } else {
            self.refresh_sender_commands();
        }
        cx.notify();
    }

    pub fn set_saved_command_scope(
        &mut self,
        id: &str,
        scope: CommandScope,
        cx: &mut Context<Self>,
    ) {
        let Some(mut command) = self
            .sender_commands
            .iter()
            .find(|command| command.id == id)
            .cloned()
        else {
            return;
        };
        command.scope = scope.clone();
        if let Err(error) = self.service.save_sender_command(command) {
            self.toast(self.tr_args(
                "Could not change scope: {error}",
                &[("error", &error.to_string())],
            ));
        } else {
            if self.sender.editing_id.as_deref() == Some(id) {
                self.sender.scope = scope;
            }
            self.refresh_sender_commands();
        }
        cx.notify();
    }

    /// The scope a remembered level refers to for the current session, falling
    /// back towards global when that level does not exist.
    pub fn scope_for_level(&self, level: &str) -> CommandScope {
        let Some(session) = self.active_session() else {
            return CommandScope::Global;
        };
        match level {
            "profile" => CommandScope::Profile {
                id: session.profile.id.clone(),
            },
            "group" => session
                .profile
                .group_id
                .clone()
                .map(|id| CommandScope::Group { id })
                .unwrap_or(CommandScope::Global),
            "kind" => CommandScope::Kind {
                kind: session.profile.kind,
            },
            _ => CommandScope::Global,
        }
    }

    // --- repeats ------------------------------------------------------------

    pub fn open_sender_repeat_dialog(&mut self, cx: &mut Context<Self>) {
        self.open_input_dialog(
            self.tr("Repeat").to_string(),
            vec![
                InputField {
                    key: "every".into(),
                    label: self.tr("Every (seconds)").to_string(),
                    secret: false,
                },
                InputField {
                    key: "times".into(),
                    label: self.tr("Times (0 = until stopped)").to_string(),
                    secret: false,
                },
            ],
            InputAction::SenderRepeat,
            vec![
                (
                    "every".into(),
                    self.settings.sender_repeat_every.max(1).to_string(),
                ),
                (
                    "times".into(),
                    self.settings.sender_repeat_times.to_string(),
                ),
            ],
            cx,
        );
    }

    pub fn apply_sender_repeat(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let every: u64 = self
            .form
            .get("every")
            .trim()
            .parse()
            .map_err(|_| "Repeat interval must be a number of seconds".to_string())?;
        let times: u32 = self
            .form
            .get("times")
            .trim()
            .parse()
            .map_err(|_| "Repeat count must be a number".to_string())?;
        if every == 0 {
            return Err("Repeat interval must be at least one second".into());
        }
        self.settings.sender_repeat_every = every.min(86_400);
        self.settings.sender_repeat_times = times;
        self.save_settings();
        self.start_sender_schedule(every.min(86_400), times, cx);
        Ok(())
    }

    pub fn start_sender_schedule(&mut self, every: u64, times: u32, cx: &mut Context<Self>) {
        let text = self.sender.input.value.clone();
        let ending = self.sender.ending;
        let units = sender_units(&text, ending);
        if units.is_empty() {
            self.sender.error = Some("Enter the command text first".into());
            cx.notify();
            return;
        }
        let all = self.sender.target_all;
        let session_id = self.active_session_id();
        if !all && session_id.is_none() {
            self.sender.error = Some("No session selected".into());
            cx.notify();
            return;
        }
        if let Some(previous) = self.sender.schedule_stop.take() {
            previous.store(true, Ordering::SeqCst);
        }
        let token = self.sender.next_schedule_token;
        self.sender.next_schedule_token += 1;
        let stop = Arc::new(AtomicBool::new(false));
        self.sender.schedule_stop = Some(stop.clone());
        self.sender.schedule = Some(ScheduleState {
            token,
            every,
            times,
            sent: 0,
            target_all: all,
            session_id: session_id.clone(),
        });
        self.sender.error = None;
        cx.spawn(async move |this, cx| {
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let targets = this
                    .update(cx, |app, _| {
                        app.schedule_targets(token, all, session_id.clone())
                    })
                    .ok()
                    .flatten();
                let Some(targets) = targets else {
                    break;
                };
                if !targets.is_empty() {
                    let prepared = this
                        .update(cx, |app, _| app.prepare_sender_batch(&targets))
                        .ok();
                    if let Some((sent, _skipped)) = prepared
                        && !sent.is_empty()
                    {
                        let rx = this
                            .update(cx, |app, cx| {
                                app.spawn_sender_sequences(
                                    &sent,
                                    units.clone(),
                                    ending,
                                    stop.clone(),
                                    cx,
                                )
                            })
                            .ok();
                        if let Some(rx) = rx {
                            let mut first_error = None;
                            while let Ok(result) = rx.recv().await {
                                if first_error.is_none() && result.error.is_some() {
                                    first_error = result.error;
                                }
                            }
                            if let Some(error) = first_error {
                                let _ = this.update(cx, |app, cx| {
                                    if app.sender.schedule.as_ref().map(|schedule| schedule.token)
                                        == Some(token)
                                    {
                                        app.sender.error = Some(error);
                                        cx.notify();
                                    }
                                });
                            }
                        }
                    }
                }
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let keep = this
                    .update(cx, |app, cx| app.schedule_after_tick(token, cx))
                    .unwrap_or(false);
                if !keep {
                    break;
                }
                let deadline = Instant::now() + Duration::from_secs(every.max(1));
                loop {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    let wait = (deadline - now).min(Duration::from_millis(50));
                    cx.background_executor().timer(wait).await;
                }
            }
            let _ = this.update(cx, |app, cx| {
                if app.sender.schedule.as_ref().map(|schedule| schedule.token) == Some(token) {
                    app.sender.schedule = None;
                    app.sender.schedule_stop = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn schedule_targets(
        &mut self,
        token: u64,
        all: bool,
        session_id: Option<String>,
    ) -> Option<Vec<String>> {
        let valid = self
            .sender
            .schedule
            .as_ref()
            .is_some_and(|schedule| schedule.token == token);
        if !valid {
            return None;
        }
        if all {
            return Some(self.sender_targets(true));
        }
        let id = session_id?;
        let Some(session) = self.sessions.get(&id) else {
            self.sender.schedule = None;
            self.sender.schedule_stop = None;
            return None;
        };
        if session.state == ConnState::Connected && !session.is_file_session() {
            Some(vec![id])
        } else {
            Some(Vec::new())
        }
    }

    fn schedule_after_tick(&mut self, token: u64, cx: &mut Context<Self>) -> bool {
        let finished = {
            let Some(schedule) = self.sender.schedule.as_mut() else {
                return false;
            };
            if schedule.token != token {
                return false;
            }
            schedule.sent += 1;
            schedule.times > 0 && schedule.sent >= schedule.times
        };
        if finished {
            self.sender.schedule = None;
            self.sender.schedule_stop = None;
        }
        cx.notify();
        !finished
    }

    pub fn schedule_status(&self) -> Option<String> {
        let schedule = self.sender.schedule.as_ref()?;
        let remaining = if schedule.times == 0 {
            "∞".to_string()
        } else {
            schedule.times.saturating_sub(schedule.sent).to_string()
        };
        Some(self.tr_format(
            "Repeating every {}s — {} left",
            &[&schedule.every.to_string(), &remaining],
        ))
    }

    // --- keyboard -----------------------------------------------------------

    pub fn handle_sender_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let focus = self.focus_kind.clone();
        if key == "escape" && !mods.modified() {
            if matches!(focus, FocusKind::SenderName) && self.sender.editing_id.is_some() {
                self.cancel_sender_edit(cx);
                return true;
            }
            self.focus_kind = FocusKind::Terminal;
            cx.notify();
            return true;
        }
        if key == "tab" {
            self.focus_kind = match focus {
                FocusKind::SenderInput => FocusKind::SenderName,
                FocusKind::SenderName => FocusKind::SenderSearch,
                FocusKind::SenderSearch => FocusKind::SenderInput,
                other => other,
            };
            cx.notify();
            return true;
        }
        if key == "enter" && !mods.modified() {
            match focus {
                FocusKind::SenderInput => {
                    self.send_sender_text(cx);
                }
                FocusKind::SenderName => self.save_sender_command(cx),
                FocusKind::SenderSearch => self.sender.page = 0,
                _ => {}
            }
            return true;
        }
        if mods.shift && key == "enter" && focus == FocusKind::SenderInput {
            self.sender.input.insert("\n");
            cx.notify();
            return true;
        }
        if key == "v" && !mods.alt && !mods.shift && (mods.control || mods.platform) {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                match focus {
                    FocusKind::SenderInput => self.sender.input.insert(&text),
                    FocusKind::SenderName => {
                        self.sender.name.insert(&text.replace(['\r', '\n'], " "));
                    }
                    FocusKind::SenderSearch => {
                        self.sender.search.insert(&text.replace(['\r', '\n'], " "));
                        self.sender.page = 0;
                    }
                    _ => {}
                }
            }
            cx.notify();
            return true;
        }
        if !mods.control && !mods.platform {
            let field = match focus {
                FocusKind::SenderInput => Some(&mut self.sender.input),
                FocusKind::SenderName => Some(&mut self.sender.name),
                FocusKind::SenderSearch => Some(&mut self.sender.search),
                _ => None,
            };
            let Some(field) = field else {
                return false;
            };
            match key {
                "backspace" => field.backspace(),
                "delete" => field.delete(),
                "left" => field.left(),
                "right" => field.right(),
                "home" => field.home(),
                "end" => field.end(),
                _ => {
                    if let Some(ch) = event.keystroke.key_char.as_deref()
                        && !ch.is_empty()
                        && ch != "\r"
                        && ch != "\n"
                    {
                        field.insert(ch);
                        if self.focus_kind == FocusKind::SenderSearch {
                            self.sender.page = 0;
                        }
                    }
                }
            }
            cx.notify();
            return true;
        }
        true
    }

    pub fn sender_ending_label(&self) -> &'static str {
        line_ending_label(self.sender.ending)
    }

    pub fn sender_target_label(&self) -> String {
        if self.sender.target_all {
            format!(
                "{} ({})",
                self.tr("All sessions"),
                self.sessions
                    .values()
                    .filter(|s| s.state == crate::state::ConnState::Connected)
                    .count()
            )
        } else {
            self.active_session()
                .map(|s| s.title())
                .unwrap_or_else(|| self.tr("Current session").to_string())
        }
    }

    pub fn sender_dialog_error(&self) -> Option<String> {
        self.sender.error.clone()
    }

    pub fn open_sender_command_editor(&mut self, cx: &mut Context<Self>) {
        self.sender.editing_id = None;
        self.sender.name.clear();
        self.focus_kind = FocusKind::SenderName;
        cx.notify();
    }

    pub fn sender_clear(&mut self, cx: &mut Context<Self>) {
        self.sender.input.clear();
        self.sender.error = None;
        cx.notify();
    }

    pub fn sender_context_menu(&mut self, id: &str, x: f32, y: f32, cx: &mut Context<Self>) {
        use crate::state::{ContextAction, ContextItem, ContextMark, ContextMenu};
        let Some(command) = self
            .sender_commands
            .iter()
            .find(|command| command.id == id)
            .cloned()
        else {
            return;
        };
        let mut color_children = vec![ContextItem {
            label: self.tr("None").to_string(),
            shortcut: None,
            disabled: false,
            action: ContextAction::SenderColor(id.to_string(), None),
            separator: false,
            checked: Some(command.color.is_none()),
            mark: Some(ContextMark::Radio),
            children: Vec::new(),
            indent: 0,
        }];
        for name in SENDER_COLOR_NAMES {
            color_children.push(ContextItem {
                label: (*name).to_string(),
                shortcut: None,
                disabled: false,
                action: ContextAction::SenderColor(id.to_string(), Some((*name).to_string())),
                separator: false,
                checked: Some(command.color.as_deref() == Some(*name)),
                mark: Some(ContextMark::Radio),
                children: Vec::new(),
                indent: 0,
            });
        }
        let ending_children = [LineEnding::None, LineEnding::Lf, LineEnding::Crlf]
            .into_iter()
            .map(|ending| ContextItem {
                label: self.tr(line_ending_label(ending)).to_string(),
                shortcut: None,
                disabled: false,
                action: ContextAction::SenderEnding(id.to_string(), ending),
                separator: false,
                checked: Some(command.ending == ending),
                mark: Some(ContextMark::Radio),
                children: Vec::new(),
                indent: 0,
            })
            .collect();
        let scope_children = self
            .sender_scope_choices()
            .into_iter()
            .map(|(scope, label)| ContextItem {
                label,
                shortcut: None,
                disabled: false,
                action: ContextAction::SenderScope(id.to_string(), scope.clone()),
                separator: false,
                checked: Some(command.scope == scope),
                mark: Some(ContextMark::Radio),
                children: Vec::new(),
                indent: 0,
            })
            .collect();
        let submenu = |label: String, children: Vec<ContextItem>| ContextItem {
            label,
            shortcut: None,
            disabled: false,
            action: ContextAction::Copy,
            separator: false,
            checked: None,
            mark: None,
            children,
            indent: 0,
        };
        let items = vec![
            ContextItem {
                label: self.tr("Edit").to_string(),
                shortcut: None,
                disabled: false,
                action: ContextAction::SenderEdit(id.to_string()),
                separator: false,
                checked: None,
                mark: None,
                children: Vec::new(),
                indent: 0,
            },
            ContextItem {
                label: self.tr("Send Repeatedly").to_string(),
                shortcut: None,
                disabled: false,
                action: ContextAction::SenderRepeat(id.to_string()),
                separator: false,
                checked: None,
                mark: None,
                children: Vec::new(),
                indent: 0,
            },
            submenu(self.tr("Color").to_string(), color_children),
            submenu(self.tr("Line ending").to_string(), ending_children),
            submenu(self.tr("Scope").to_string(), scope_children),
            ContextItem::separator(),
            ContextItem {
                label: self.tr("Delete").to_string(),
                shortcut: None,
                disabled: false,
                action: ContextAction::SenderDelete(id.to_string()),
                separator: false,
                checked: None,
                mark: None,
                children: Vec::new(),
                indent: 0,
            },
        ];
        self.context_menu = Some(ContextMenu { x, y, items });
        cx.notify();
    }

    pub fn sender_error_text(&self) -> Option<String> {
        self.sender.error.clone()
    }

    pub fn sender_open_repeat(&mut self, cx: &mut Context<Self>) {
        self.open_sender_repeat_dialog(cx);
    }

    pub fn sender_is_repeating(&self) -> bool {
        self.sender.schedule.is_some()
    }

    pub fn sender_scope_label(&self) -> String {
        self.sender_scope_label_for(&self.sender.scope)
    }

    pub fn sender_ui_mut(&mut self) -> &mut SenderUi {
        &mut self.sender
    }

    pub fn sender_dialog_is_open(&self) -> bool {
        matches!(self.dialog, Some(Dialog::Input(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sender_units_split_lines_and_keep_empty_lines() {
        assert_eq!(
            sender_units("echo one\r\necho two\n\necho three", LineEnding::Lf),
            vec!["echo one\n", "echo two\n", "\n", "echo three\n"]
        );
    }

    #[test]
    fn sender_units_handle_trailing_newline_and_none_ending() {
        assert_eq!(
            sender_units("one\ntwo\n", LineEnding::Crlf),
            vec!["one\r\n", "two\r\n"]
        );
        assert_eq!(
            sender_units("one\ntwo", LineEnding::None),
            vec!["one", "two"]
        );
        assert!(sender_units("", LineEnding::Lf).is_empty());
    }

    #[test]
    fn first_line_name_skips_blank_lines() {
        assert_eq!(first_sender_line("\n  ls -la\npwd"), "ls -la");
        assert_eq!(first_sender_line("   \n\n"), "");
    }
}
