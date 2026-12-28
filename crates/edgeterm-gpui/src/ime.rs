//! IME text delivery for the terminal.
//!
//! The native IME preedit is shown at the cursor and never sent to the
//! session; only committed text is written, once, through the same path as
//! keyboard input. Regular keys are handled in `on_key_down` and stop
//! propagation, so the platform's per-key text callback only fires for IME
//! commits and pasted text.

use std::ops::Range;

use gpui::{
    Bounds, ClipboardItem, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window,
};

use crate::state::{ConnState, EdgeTermApp, FocusKind};

impl EdgeTermApp {
    pub fn clear_ime_preedit(&mut self, cx: &mut Context<Self>) {
        self.ime_marked.clear();
        for session in self.sessions.values_mut() {
            session.ime_preedit.clear();
        }
        cx.notify();
    }

    fn ime_target(&self) -> Option<String> {
        if self.focus_kind != FocusKind::Terminal || self.dialog.is_some() {
            return None;
        }
        let id = self.active_session_id()?;
        let session = self.sessions.get(&id)?;
        if session.state != ConnState::Connected || session.is_transfer_active() {
            return None;
        }
        Some(id)
    }

    /// Whether a non-terminal text field (or a dialog input) currently owns
    /// text input and can receive IME commits.
    fn ime_field_target(&self) -> bool {
        if self.dialog.is_some() {
            return (matches!(self.dialog, Some(crate::state::Dialog::Display))
                && self.display_edit.is_some())
                || self.form.has_active_text();
        }
        match self.focus_kind {
            FocusKind::SenderInput | FocusKind::SenderName | FocusKind::SenderSearch => true,
            FocusKind::Find => self.find.open,
            FocusKind::SessionFilter | FocusKind::FilerPath(_) => true,
            _ => false,
        }
    }

    fn ime_commit_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(session_id) = self.ime_target() else {
            return;
        };
        self.note_ai_activity(&session_id, cx);
        if let Some(session) = self.sessions.get_mut(&session_id) {
            if let Some(term) = session.term.as_mut() {
                term.scroll_to_bottom();
            }
            if !session.ai_session {
                for ch in text.chars() {
                    if !ch.is_control() {
                        session.input_buffer.push(ch);
                    }
                }
            }
        }
        if !text.is_empty() {
            self.refresh_suggestions(&session_id);
            if let Err(error) = self.write_session_input(&session_id, text) {
                self.toast(error);
            }
        }
        cx.notify();
    }
}

impl EntityInputHandler for EdgeTermApp {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        None
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        if self.ime_marked.is_empty() {
            None
        } else {
            Some(0..self.ime_marked.encode_utf16().count())
        }
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.clear_ime_preedit(cx);
    }

    fn paste(&mut self, item: ClipboardItem, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = item.text() else {
            return;
        };
        let Some(session_id) = self.ime_target() else {
            return;
        };
        self.paste_text(session_id, text, false, cx);
    }

    fn replace_text_in_range(
        &mut self,
        _replacement_range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() || self.focus_kind != FocusKind::Terminal {
            if self.ime_field_target() {
                self.clear_ime_preedit(cx);
                self.ime_commit_focused(text, cx);
                cx.notify();
            }
            return;
        }
        if self.ime_target().is_none() {
            return;
        }
        self.clear_ime_preedit(cx);
        self.ime_commit_text(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _replacement_range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(session_id) = self.ime_target() {
            self.ime_marked = new_text.to_string();
            if let Some(session) = self.sessions.get_mut(&session_id) {
                session.ime_preedit = new_text.to_string();
            }
            cx.notify();
            return;
        }
        if self.ime_field_target() {
            // There is no inline preedit for custom fields, but remembering
            // the mark keeps Enter/Escape from leaking to the app while the
            // IME is composing.
            self.ime_marked = new_text.to_string();
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(element_bounds)
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        self.ime_target().is_some() || self.ime_field_target()
    }
}
