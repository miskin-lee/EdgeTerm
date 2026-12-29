//! IME text delivery for the terminal.
//!
//! The native IME preedit is shown at the cursor and never sent to the
//! session; only committed text is written, once, through the same path as
//! keyboard input. Regular keys are handled in `on_key_down` and stop
//! propagation, so the platform's per-key text callback only fires for IME
//! commits and pasted text.

use std::ops::Range;

use gpui::Styled;
use gpui::{
    App, Bounds, Canvas, ClipboardItem, Context, EntityInputHandler, Global, Pixels, Point,
    UTF16Selection, Window, canvas,
};

use crate::state::{ConnState, Dialog, EdgeTermApp, FocusKind};

/// Screen bounds of the focused non-terminal text field's caret, recorded
/// while painting so the IME candidate window can anchor near the caret.
#[derive(Default)]
struct ImeFieldCaret(Option<Bounds<Pixels>>);

impl Global for ImeFieldCaret {}

/// Screen bounds of the composing terminal's preedit overlay, recorded while
/// painting for the same purpose in the terminal path.
#[derive(Default)]
struct ImeTerminalCaret(Option<Bounds<Pixels>>);

impl Global for ImeTerminalCaret {}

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
    pub(crate) fn ime_field_target(&self) -> bool {
        if self.dialog.is_some() {
            return (matches!(self.dialog, Some(crate::state::Dialog::Display))
                && self.display_edit.is_some())
                || self.form.has_active_text();
        }
        match self.focus_kind {
            FocusKind::SenderInput
            | FocusKind::SenderName
            | FocusKind::SenderSearch
            | FocusKind::SenderEvery
            | FocusKind::SenderTimes => true,
            FocusKind::Find => self.find.open,
            FocusKind::SessionFilter | FocusKind::FilerPath(_) => true,
            _ => false,
        }
    }

    /// UTF-16 caret offset in the focused non-terminal text field, if one is
    /// active. Mirrors `ime_field_target` so the platform can anchor the IME
    /// candidate window at the caret.
    fn ime_field_caret_utf16(&self) -> Option<Range<usize>> {
        let (value, cursor) = if self.dialog.is_some() {
            if matches!(self.dialog, Some(Dialog::Display)) {
                let edit = self.display_edit.as_ref()?;
                (&edit.text.value, edit.text.cursor)
            } else {
                let field = self.form.values.get(self.form.active.as_deref()?)?;
                (&field.value, field.cursor)
            }
        } else {
            match &self.focus_kind {
                FocusKind::SenderInput => (&self.sender.input.value, self.sender.input.cursor),
                FocusKind::SenderName => (&self.sender.name.value, self.sender.name.cursor),
                FocusKind::SenderSearch => (&self.sender.search.value, self.sender.search.cursor),
                FocusKind::SenderEvery => (
                    &self.sender.repeat_every.value,
                    self.sender.repeat_every.cursor,
                ),
                FocusKind::SenderTimes => (
                    &self.sender.repeat_times.value,
                    self.sender.repeat_times.cursor,
                ),
                FocusKind::Find if self.find.open => {
                    (&self.find.query.value, self.find.query.cursor)
                }
                FocusKind::SessionFilter => {
                    (&self.session_filter.value, self.session_filter.cursor)
                }
                FocusKind::FilerPath(_) => {
                    let (_, edit) = self.filer_path_edit.as_ref()?;
                    (&edit.value, edit.cursor)
                }
                _ => return None,
            }
        };
        let offset: usize = value.chars().take(cursor).map(char::len_utf16).sum();
        Some(offset..offset)
    }

    /// Invisible overlay child for a focused text field's caret that records
    /// the caret's screen bounds while painting, so XIM can place the
    /// candidate window next to the caret instead of at the window corner.
    pub(crate) fn ime_caret_probe(&self) -> Canvas<()> {
        Self::caret_probe(|bounds, cx| cx.set_global(ImeFieldCaret(Some(bounds))))
    }

    /// Same as `ime_caret_probe` for the terminal's preedit overlay, which is
    /// positioned at the terminal cursor cell while the IME is composing.
    pub(crate) fn ime_terminal_caret_probe(&self) -> Canvas<()> {
        Self::caret_probe(|bounds, cx| cx.set_global(ImeTerminalCaret(Some(bounds))))
    }

    fn caret_probe(record: fn(Bounds<Pixels>, &mut App)) -> Canvas<()> {
        canvas(|_, _, _| (), move |bounds, _, _, cx| record(bounds, cx))
            .absolute()
            .size_full()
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
        // The X11 IME asks for the selection to compute the SpotLocation that
        // anchors the candidate window; returning the caret offset lets it
        // proceed to `bounds_for_range`.
        if let Some(caret) = self.ime_field_caret_utf16() {
            return Some(UTF16Selection {
                range: caret,
                reversed: false,
            });
        }
        // Terminal: the caret sits at the end of the input line. A non-None
        // selection lets the platform query the terminal caret bounds below.
        let session_id = self.ime_target()?;
        let session = self.sessions.get(&session_id)?;
        let end = session.input_buffer.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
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
            // Remembering the mark keeps Enter/Escape from leaking to the app
            // while the IME is composing; the focused field renders the mark
            // inline as preedit via `field_parts`.
            self.ime_marked = new_text.to_string();
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Prefer the focused field caret bounds recorded while painting; fall
        // back to the whole element for other targets.
        if self.ime_field_target()
            && let Some(bounds) = cx.try_global::<ImeFieldCaret>().and_then(|caret| caret.0)
        {
            return Some(bounds);
        }
        // Terminal: trust the probe only while an IME composition is showing,
        // since the preedit overlay carrying the probe renders in exactly
        // those frames and otherwise a stale value could leak in.
        if self.ime_target().is_some()
            && self.sessions.values().any(|s| !s.ime_preedit.is_empty())
            && let Some(bounds) = cx
                .try_global::<ImeTerminalCaret>()
                .and_then(|caret| caret.0)
        {
            return Some(bounds);
        }
        Some(element_bounds)
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        // Without per-glyph hit testing the best available answer is the
        // focused field's caret offset; `None` disables IME repositioning.
        self.ime_field_caret_utf16().map(|range| range.end)
    }

    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        self.ime_target().is_some() || self.ime_field_target()
    }
}
