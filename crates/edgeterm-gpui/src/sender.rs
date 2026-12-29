//! Sender pane: sending text to one or all sessions, saved command tags,
//! scoping, pagination and timed repeats.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{Context, KeyDownEvent};

use edgeterm_core::model::{CommandScope, LineEnding, SavedCommand};

use crate::state::{
    ConnState, EdgeTermApp, FocusKind, SENDER_COLOR_NAMES, ScheduleSpec, ScheduleState,
    line_ending_label, line_ending_suffix,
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

/// A tag name never spans lines; control characters are dropped as they are
/// typed or pasted, and the field caps at 80 characters.
pub fn clean_sender_name(text: &str) -> String {
    text.chars()
        .filter(|ch| *ch != '\r' && *ch != '\n')
        .collect()
}

const REPEAT_MIN_EVERY: u64 = 1;
const REPEAT_MAX_EVERY: u64 = 86_400;
const REPEAT_MAX_TIMES: u32 = 100_000;

/// `90` -> "1 min 30 s", `3600` -> "1 h".
pub fn describe_every(seconds: u64) -> String {
    let mut parts = Vec::new();
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let rest = seconds % 60;
    if hours > 0 {
        parts.push(format!("{hours} h"));
    }
    if minutes > 0 {
        parts.push(format!("{minutes} min"));
    }
    if rest > 0 || parts.is_empty() {
        parts.push(format!("{rest} s"));
    }
    parts.join(" ")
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
        if let Err(error) = self.write_session_input(session_id, unit) {
            if tracked.is_some()
                && let Some(session) = self.sessions.get_mut(session_id)
            {
                session.clear_activity();
            }
            return Err(error);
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
            && let Err(error) = self
                .service
                .record_command(text, &session.profile.address())
        {
            edgeterm_core::log_error!("EdgeTerm: could not record command history: {error}");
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
        self.sender.selected_id = Some(id.to_string());
        if self.sender.more_open {
            self.sender.more_open = false;
            self.sender.search.clear();
            self.sender.page = 0;
            if self.focus_kind == FocusKind::SenderSearch {
                self.focus_kind = FocusKind::Terminal;
            }
        }
        if self.sender.sending {
            cx.notify();
            return;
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

    pub fn set_sender_target(&mut self, target_all: bool, cx: &mut Context<Self>) {
        self.sender.target_all = target_all;
        cx.notify();
    }

    pub fn set_sender_ending(&mut self, ending: LineEnding, cx: &mut Context<Self>) {
        self.sender.ending = ending;
        cx.notify();
    }

    pub fn toggle_sender_repeat(&mut self, cx: &mut Context<Self>) {
        self.sender.repeat_open = !self.sender.repeat_open;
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
                || command.text.to_lowercase().contains(search)
                || self
                    .sender_scope_label_for(&command.scope)
                    .to_lowercase()
                    .contains(search))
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
        if self.sender.page + 1 < pages {
            self.sender.page += 1;
        }
        cx.notify();
    }

    pub fn sender_prev_page(&mut self, cx: &mut Context<Self>) {
        if self.sender.page > 0 {
            self.sender.page -= 1;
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

    /// The chain entry for a remembered level, or the nearest broader one when
    /// the tab has no such level (a quick-connect tab has no profile or group).
    fn scope_for_level(&self, level: &str) -> CommandScope {
        let chain = self.scope_chain();
        let levels = ["profile", "group", "kind", "global"];
        let start = levels.iter().position(|item| *item == level).unwrap_or(3);
        for candidate in &levels[start..] {
            let matches: Vec<&CommandScope> = chain
                .iter()
                .filter(|scope| scope_level(scope) == *candidate)
                .collect();
            if let Some(scope) = matches.last() {
                return (*scope).clone();
            }
        }
        chain.first().cloned().unwrap_or(CommandScope::Global)
    }

    pub fn open_sender_save_menu(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        use crate::state::{ContextAction, ContextItem, ContextMark, ContextMenu};
        if self.sender.input.value.is_empty() {
            return;
        }
        if self.sender.editing_id.is_none() && self.sender_commands.len() >= 1000 {
            return;
        }
        let editing_scope = self.sender.editing_id.as_ref().and_then(|id| {
            self.sender_commands
                .iter()
                .find(|command| &command.id == id)
                .map(|command| command.scope.clone())
        });
        let preselected =
            editing_scope.unwrap_or_else(|| self.scope_for_level(&self.settings.sender_save_level));
        let heading = if self.sender.editing_id.is_some() {
            self.tr("Update and list under")
        } else {
            self.tr("Save and list under")
        };
        let mut items = vec![ContextItem::heading(heading)];
        for (scope, label) in self.sender_scope_choices() {
            let mut item = ContextItem::blank(ContextAction::SenderSaveWithScope(scope.clone()));
            item.label = label;
            item.checked = Some(scope == preselected);
            item.mark = Some(ContextMark::Radio);
            items.push(item);
        }
        let mut menu = ContextMenu::at(x, y, items);
        menu.align_right = true;
        self.context_menu = Some(menu);
        self.sender.save_picker = Some((x, y));
        cx.notify();
    }

    pub fn save_sender_command_with_scope(&mut self, scope: CommandScope, cx: &mut Context<Self>) {
        let text = self.sender.input.value.clone();
        if text.trim().is_empty() {
            self.sender.error = Some("Enter the command text first".into());
            cx.notify();
            return;
        }
        let mut name = clean_sender_name(self.sender.name.value.trim());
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
        let color = self.sender.editing_id.as_ref().and_then(|id| {
            self.sender_commands
                .iter()
                .find(|command| &command.id == id)
                .and_then(|command| command.color.clone())
        });
        let command = SavedCommand {
            id: self.sender.editing_id.clone().unwrap_or_default(),
            name,
            text,
            ending: self.sender.ending,
            scope: scope.clone(),
            color,
        };
        self.settings.sender_save_level = scope_level(&scope).to_string();
        self.save_settings();
        match self.service.save_sender_command(command) {
            Ok(saved) => {
                self.refresh_sender_commands();
                self.sender.selected_id = Some(saved.id.clone());
                self.sender.name.clear();
                self.sender.editing_id = None;
                self.sender.scope = scope;
                self.sender.error = None;
                self.toast(self.tr_format("Saved command \"{}\"", &[&saved.name]));
            }
            Err(error) => self.sender.error = Some(error.to_string()),
        }
        self.sender.save_picker = None;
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
        self.sender.selected_id = Some(id.to_string());
        self.begin_sender_repeat(command.text, command.ending, cx);
    }

    pub fn open_sender_more(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        self.sender.more_open = true;
        self.sender.more_anchor = (x, y);
        self.sender.search.clear();
        self.sender.page = 0;
        self.focus_kind = FocusKind::SenderSearch;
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
        if self.sender.draft.is_none() {
            self.sender.draft = Some(crate::state::SenderDraft {
                input: self.sender.input.clone(),
                name: self.sender.name.clone(),
                ending: self.sender.ending,
            });
        }
        self.sender.editing_id = Some(command.id.clone());
        if command.name == command.text || command.name == first_sender_line(&command.text) {
            self.sender.name = crate::state::EditableText::default();
        } else {
            self.sender.name = crate::state::EditableText::new(command.name);
        }
        self.sender.input = crate::state::EditableText::new(command.text);
        self.sender.ending = command.ending;
        self.sender.scope = command.scope.clone();
        self.sender.selected_id = Some(command.id.clone());
        self.sender.error = None;
        self.focus_kind = FocusKind::SenderName;
        if self.sender.more_open {
            self.sender.more_open = false;
            self.sender.search.clear();
            self.sender.page = 0;
        }
        cx.notify();
    }

    pub fn delete_saved_command(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.service.delete_sender_command(id) {
            Ok(()) => {
                if self.sender.editing_id.as_deref() == Some(id) {
                    self.cancel_sender_edit(cx);
                }
                if self.sender.selected_id.as_deref() == Some(id) {
                    self.sender.selected_id = None;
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
            if self.sender.editing_id.as_deref() == Some(id) {
                self.sender.ending = ending;
            }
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

    // --- repeats ------------------------------------------------------------

    /// Readings of the repeat strip, clamped to the supported range and
    /// remembered for the next time the strip opens.
    fn repeat_settings_from_fields(&mut self) -> (u64, u32) {
        let every = self
            .sender
            .repeat_every
            .value
            .trim()
            .parse::<u64>()
            .unwrap_or(self.settings.sender_repeat_every)
            .clamp(REPEAT_MIN_EVERY, REPEAT_MAX_EVERY);
        let times = self
            .sender
            .repeat_times
            .value
            .trim()
            .parse::<u32>()
            .unwrap_or(self.settings.sender_repeat_times)
            .min(REPEAT_MAX_TIMES);
        self.sender.repeat_every = crate::state::EditableText::new(every.to_string());
        self.sender.repeat_times = crate::state::EditableText::new(times.to_string());
        self.settings.sender_repeat_every = every;
        self.settings.sender_repeat_times = times;
        self.save_settings();
        (every, times)
    }

    /// Starts repeating what the composer holds, using the strip's settings.
    pub fn start_sender_repeat(&mut self, cx: &mut Context<Self>) {
        let (every, times) = self.repeat_settings_from_fields();
        let text = self.sender.input.value.clone();
        let ending = self.sender.ending;
        self.start_sender_schedule(text, ending, every, times, cx);
    }

    /// Starts repeating a saved command right away with the remembered
    /// interval; the strip stays open so the settings can be changed.
    pub fn begin_sender_repeat(
        &mut self,
        text: String,
        ending: LineEnding,
        cx: &mut Context<Self>,
    ) {
        let every = self
            .settings
            .sender_repeat_every
            .clamp(REPEAT_MIN_EVERY, REPEAT_MAX_EVERY);
        let times = self.settings.sender_repeat_times.min(REPEAT_MAX_TIMES);
        self.sender.repeat_every = crate::state::EditableText::new(every.to_string());
        self.sender.repeat_times = crate::state::EditableText::new(times.to_string());
        self.start_sender_schedule(text, ending, every, times, cx);
    }

    pub fn start_sender_schedule(
        &mut self,
        text: String,
        ending: LineEnding,
        every: u64,
        times: u32,
        cx: &mut Context<Self>,
    ) {
        let units = sender_units(&text, ending);
        if units.is_empty() {
            self.sender.error = Some("enter a command before repeating it".into());
            cx.notify();
            return;
        }
        let all = self.sender.target_all;
        let session_id = self.active_session_id();
        if !all && session_id.is_none() {
            self.sender.error = Some("no session selected".into());
            cx.notify();
            return;
        }
        if let Some(previous) = self.sender.schedule_stop.take() {
            previous.store(true, Ordering::SeqCst);
        }
        let every = every.clamp(REPEAT_MIN_EVERY, REPEAT_MAX_EVERY);
        let times = times.min(REPEAT_MAX_TIMES);
        let token = self.sender.next_schedule_token;
        self.sender.next_schedule_token += 1;
        let stop = Arc::new(AtomicBool::new(false));
        self.sender.schedule_stop = Some(stop.clone());
        let spec = ScheduleSpec {
            text,
            ending,
            target_all: all,
            session_id,
            every,
            times,
        };
        let ending = spec.ending;
        self.sender.schedule = Some(ScheduleState {
            token,
            spec,
            sent: 0,
            next_at: None,
        });
        self.sender.repeat_open = true;
        self.sender.error = None;
        cx.spawn(async move |this, cx| {
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let _ = this.update(cx, |app, cx| {
                    if let Some(schedule) = app.sender.schedule.as_mut()
                        && schedule.token == token
                    {
                        schedule.next_at = None;
                    }
                    cx.notify();
                });
                let targets = this
                    .update(cx, |app, _| app.schedule_targets(token))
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
        // Keep the status line's countdown fresh while the schedule runs.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let alive = this
                    .update(cx, |app, cx| {
                        let active = app
                            .sender
                            .schedule
                            .as_ref()
                            .is_some_and(|schedule| schedule.token == token);
                        if active {
                            cx.notify();
                        }
                        active
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn schedule_targets(&mut self, token: u64) -> Option<Vec<String>> {
        let spec = {
            let schedule = self.sender.schedule.as_ref()?;
            if schedule.token != token {
                return None;
            }
            schedule.spec.clone()
        };
        if spec.target_all {
            return Some(self.sender_targets(true));
        }
        let id = spec.session_id?;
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
            let done = schedule.spec.times > 0 && schedule.sent >= schedule.spec.times;
            if !done {
                schedule.next_at =
                    Some(Instant::now() + Duration::from_secs(schedule.spec.every.max(1)));
            }
            done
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
        let spec = &schedule.spec;
        let every = self.tr_args("every {every}", &[("every", &describe_every(spec.every))]);
        let target = if spec.target_all {
            self.tr("all sessions")
        } else {
            self.tr("one session")
        };
        let count = if spec.times > 0 {
            self.tr_args(
                "sent {count} of {times}",
                &[
                    ("count", &schedule.sent.to_string()),
                    ("times", &spec.times.to_string()),
                ],
            )
        } else {
            self.tr_args("sent {count}", &[("count", &schedule.sent.to_string())])
        };
        let tail = match schedule.next_at {
            Some(next_at) => {
                let seconds = next_at
                    .saturating_duration_since(Instant::now())
                    .as_secs_f64()
                    .ceil() as u64;
                self.tr_args(
                    " · next in {seconds} s",
                    &[("seconds", &seconds.to_string())],
                )
            }
            None => self.tr(" · sending…").to_string(),
        };
        Some(format!(
            "{} {} {} · {} · {}{}",
            self.tr("Repeating"),
            first_sender_line(&spec.text),
            every,
            target,
            count,
            tail
        ))
    }

    /// Compact status for the collapsed quickbar's repeat button.
    pub fn schedule_compact_title(&self) -> String {
        let Some(schedule) = self.sender.schedule.as_ref() else {
            return self.tr("Stop repeat").to_string();
        };
        self.tr_args(
            "Repeating {text} · click to stop",
            &[("text", &first_sender_line(&schedule.spec.text))],
        )
    }

    // --- keyboard -----------------------------------------------------------

    pub fn handle_sender_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let focus = self.focus_kind.clone();
        if key == "escape" && !mods.modified() {
            if self.sender.editing_id.is_some()
                && matches!(focus, FocusKind::SenderName | FocusKind::SenderInput)
            {
                self.cancel_sender_edit(cx);
                return true;
            }
            if self.sender.more_open {
                self.sender.more_open = false;
                self.sender.search.clear();
                self.sender.page = 0;
            }
            self.sender.repeat_open = false;
            self.focus_kind = FocusKind::Terminal;
            cx.notify();
            return true;
        }
        if key == "tab" {
            self.focus_kind = match focus {
                FocusKind::SenderInput => FocusKind::SenderName,
                FocusKind::SenderName => FocusKind::SenderSearch,
                FocusKind::SenderSearch => FocusKind::SenderInput,
                FocusKind::SenderEvery => FocusKind::SenderTimes,
                FocusKind::SenderTimes => FocusKind::SenderInput,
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
                FocusKind::SenderName => {
                    if let Some((x, y)) = self.save_picker_anchor() {
                        self.open_sender_save_menu(x, y, cx);
                    }
                }
                FocusKind::SenderSearch => self.sender.page = 0,
                FocusKind::SenderEvery | FocusKind::SenderTimes => {
                    self.start_sender_repeat(cx);
                }
                _ => {}
            }
            return true;
        }
        if key == "enter"
            && (mods.shift || mods.control || mods.platform)
            && !mods.alt
            && focus == FocusKind::SenderInput
        {
            self.sender.input.insert("\n");
            cx.notify();
            return true;
        }
        if key == "v" && !mods.alt && !mods.shift && (mods.control || mods.platform) {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                match focus {
                    FocusKind::SenderInput => self.sender.input.insert(&text),
                    FocusKind::SenderName => {
                        let cleaned = clean_sender_name(&text);
                        if !cleaned.is_empty() && self.sender.name.value.chars().count() < 80 {
                            self.sender.name.insert(&cleaned);
                        }
                    }
                    FocusKind::SenderSearch => {
                        self.sender.search.insert(&text.replace(['\r', '\n'], " "));
                        self.sender.page = 0;
                    }
                    FocusKind::SenderEvery => {
                        let digits: String =
                            text.chars().filter(|ch| ch.is_ascii_digit()).collect();
                        if !digits.is_empty() {
                            self.sender.repeat_every.insert(&digits);
                        }
                    }
                    FocusKind::SenderTimes => {
                        let digits: String =
                            text.chars().filter(|ch| ch.is_ascii_digit()).collect();
                        if !digits.is_empty() {
                            self.sender.repeat_times.insert(&digits);
                        }
                    }
                    _ => {}
                }
            }
            cx.notify();
            return true;
        }
        if !mods.control && !mods.platform {
            let digits_only = matches!(focus, FocusKind::SenderEvery | FocusKind::SenderTimes);
            let field = match focus {
                FocusKind::SenderInput => Some(&mut self.sender.input),
                FocusKind::SenderName => Some(&mut self.sender.name),
                FocusKind::SenderSearch => Some(&mut self.sender.search),
                FocusKind::SenderEvery => Some(&mut self.sender.repeat_every),
                FocusKind::SenderTimes => Some(&mut self.sender.repeat_times),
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
                        let accepted = if digits_only {
                            ch.chars().all(|c| c.is_ascii_digit())
                                && field.value.chars().count() < 6
                        } else if self.focus_kind == FocusKind::SenderName {
                            field.value.chars().count() < 80
                        } else {
                            true
                        };
                        if accepted {
                            field.insert(ch);
                            if self.focus_kind == FocusKind::SenderSearch {
                                self.sender.page = 0;
                            }
                        }
                    }
                }
            }
            cx.notify();
            return true;
        }
        true
    }

    fn save_picker_anchor(&self) -> Option<(f32, f32)> {
        let (x, y) = self.sender.save_anchor;
        (x > 0.0 || y > 0.0).then_some((x, y))
    }

    pub fn sender_target_label(&self) -> String {
        if self.sender.target_all {
            let count = self
                .sessions
                .values()
                .filter(|s| s.state == ConnState::Connected && !s.is_file_session())
                .count();
            self.tr_args("All Sessions ({count})", &[("count", &count.to_string())])
        } else {
            self.tr("Current Session").to_string()
        }
    }

    pub fn sender_clear(&mut self, cx: &mut Context<Self>) {
        self.sender.input.clear();
        self.sender.error = None;
        if self.sender.editing_id.is_none() {
            self.sender.selected_id = None;
        }
        cx.notify();
    }

    pub fn open_sender_ending_menu(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        use crate::state::{ContextAction, ContextItem, ContextMark, ContextMenu};
        let items = [LineEnding::None, LineEnding::Lf, LineEnding::Crlf]
            .into_iter()
            .map(|ending| {
                let mut item = ContextItem::blank(ContextAction::SenderSetEnding(ending));
                item.label = self.tr(line_ending_label(ending)).to_string();
                item.checked = Some(self.sender.ending == ending);
                item.mark = Some(ContextMark::Radio);
                item
            })
            .collect();
        let mut menu = ContextMenu::at(x, y, items);
        menu.align_right = true;
        self.context_menu = Some(menu);
        cx.notify();
    }

    pub fn open_sender_target_menu(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        use crate::state::{ContextAction, ContextItem, ContextMark, ContextMenu};
        let mut items = Vec::new();
        for (target_all, label) in [
            (false, self.tr("Current Session").to_string()),
            (
                true,
                self.tr_args(
                    "All Sessions ({count})",
                    &[(
                        "count",
                        &self
                            .sessions
                            .values()
                            .filter(|s| s.state == ConnState::Connected && !s.is_file_session())
                            .count()
                            .to_string(),
                    )],
                ),
            ),
        ] {
            let mut item = ContextItem::blank(ContextAction::SenderSetTarget(target_all));
            item.label = label;
            item.checked = Some(self.sender.target_all == target_all);
            item.mark = Some(ContextMark::Radio);
            items.push(item);
        }
        let mut menu = ContextMenu::at(x, y, items);
        menu.align_right = true;
        self.context_menu = Some(menu);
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
        let theme = self.theme();
        let mut color_children = Vec::new();
        {
            let mut item = ContextItem::blank(ContextAction::SenderColor(id.to_string(), None));
            item.label = self.tr("None").to_string();
            item.checked = Some(command.color.is_none());
            item.mark = Some(ContextMark::Radio);
            item.swatch = Some(None);
            color_children.push(item);
        }
        for name in SENDER_COLOR_NAMES {
            let mut item = ContextItem::blank(ContextAction::SenderColor(
                id.to_string(),
                Some((*name).to_string()),
            ));
            item.label = self.tr(color_label(name)).to_string();
            item.checked = Some(command.color.as_deref() == Some(*name));
            item.mark = Some(ContextMark::Radio);
            item.swatch = Some(Some(crate::state::sender_color_hex(&theme, name)));
            color_children.push(item);
        }
        let ending_children = [LineEnding::None, LineEnding::Lf, LineEnding::Crlf]
            .into_iter()
            .map(|ending| {
                let mut item =
                    ContextItem::blank(ContextAction::SenderEnding(id.to_string(), ending));
                item.label = self.tr(line_ending_label(ending)).to_string();
                item.checked = Some(command.ending == ending);
                item.mark = Some(ContextMark::Radio);
                item
            })
            .collect();
        let scope_children = self
            .sender_scope_choices()
            .into_iter()
            .map(|(scope, label)| {
                let mut item =
                    ContextItem::blank(ContextAction::SenderScope(id.to_string(), scope.clone()));
                item.label = label;
                item.checked = Some(command.scope == scope);
                item.mark = Some(ContextMark::Radio);
                item
            })
            .collect();
        let submenu = |label: String, icon: &'static str, children: Vec<ContextItem>| {
            let mut item = ContextItem::blank(ContextAction::Copy);
            item.label = label;
            item.icon = Some(icon);
            item.children = children;
            item
        };
        let mut edit = ContextItem::blank(ContextAction::SenderEdit(id.to_string()));
        edit.label = self.tr("Edit").to_string();
        edit.icon = Some("ui/edit.svg");
        let mut repeat = ContextItem::blank(ContextAction::SenderRepeat(id.to_string()));
        repeat.label = self.tr("Send Repeatedly").to_string();
        repeat.icon = Some("ui/watch.svg");
        let mut delete = ContextItem::blank(ContextAction::SenderDelete(id.to_string()));
        delete.label = self.tr("Delete").to_string();
        delete.icon = Some("ui/trash.svg");
        delete.danger = true;
        let items = vec![
            edit,
            repeat,
            submenu(
                self.tr("Color").to_string(),
                "ui/symbol-color.svg",
                color_children,
            ),
            submenu(
                self.tr("Line ending").to_string(),
                "ui/newline.svg",
                ending_children,
            ),
            submenu(
                self.tr("Scope").to_string(),
                "ui/target.svg",
                scope_children,
            ),
            ContextItem::separator(),
            delete,
        ];
        self.context_menu = Some(ContextMenu::at(x, y, items));
        self.sender.selected_id = Some(id.to_string());
        cx.notify();
    }
}

fn color_label(name: &str) -> &'static str {
    match name {
        "red" => "Red",
        "orange" => "Orange",
        "yellow" => "Yellow",
        "green" => "Green",
        "teal" => "Teal",
        "blue" => "Blue",
        "purple" => "Purple",
        "pink" => "Pink",
        _ => "",
    }
}
