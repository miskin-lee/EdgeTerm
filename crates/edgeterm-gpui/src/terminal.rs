//! Terminal screen state backed by `vt100` and the theme palettes.

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU16;

use encoding_rs::Encoding;
use vt100::Callbacks;

use crate::find::{self, FindOptions, MatchSpan};
use crate::semantic;
use crate::theme::{Theme, ThemeMode};

/// Selection/find scope in absolute buffer coordinates (scrollback included); the end column is exclusive.
pub type FindScope = ((usize, u16), (usize, u16));

/// A terminal selection in absolute buffer rows, scrollback included.
pub type Selection = ((usize, u16), (usize, u16));

#[derive(Clone, Debug)]
pub struct FindSegment {
    /// Absolute row index counted from the top of the buffer (scrollback included).
    pub row: usize,
    pub start_col: u16,
    /// Exclusive end column.
    pub end_col: u16,
}

#[derive(Clone, Debug)]
pub struct FindMatch {
    pub start: (usize, u16),
    pub end: (usize, u16),
    pub segments: Vec<FindSegment>,
}

/// Find highlight for the renderer: pre-grouped by absolute row, with the active match index and scope.
#[derive(Clone, Default)]
pub struct FindHighlight {
    pub rows: HashMap<usize, Vec<(u16, u16, usize)>>,
    pub active: i32,
    pub scope: Option<FindScope>,
}

pub fn build_find_highlight(
    matches: &[FindMatch],
    active: i32,
    scope: Option<FindScope>,
) -> FindHighlight {
    let mut rows: HashMap<usize, Vec<(u16, u16, usize)>> = HashMap::new();
    for (index, matched) in matches.iter().enumerate() {
        for segment in &matched.segments {
            rows.entry(segment.row)
                .or_default()
                .push((segment.start_col, segment.end_col, index));
        }
    }
    FindHighlight {
        rows,
        active,
        scope,
    }
}

struct BufferSnapshot {
    text: String,
    char_pos: Vec<(usize, u16)>,
    byte_to_char: Vec<usize>,
    cols: u16,
    total_rows: usize,
    scrollback_len: usize,
}

#[derive(Clone)]
pub struct Run {
    pub text: String,
    /// Number of terminal columns this run covers, so the renderer can pin
    /// each span to the exact cell grid.
    pub cols: u16,
    pub fg: u32,
    pub bg: u32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// Set on the cursor cell so the renderer can draw the configured shape.
    pub cursor: CursorShape,
}

/// The shapes the Display Settings "Cursor" control offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CursorShape {
    #[default]
    None,
    Block,
    Underline,
    Bar,
}

impl CursorShape {
    pub fn from_setting(value: &str) -> Self {
        match value {
            "bar" => CursorShape::Bar,
            "underline" => CursorShape::Underline,
            _ => CursorShape::Block,
        }
    }
}

/// A working directory the shell announced with an OSC sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedCwd {
    /// Host part of an OSC 7 URL; empty when the sequence carried none.
    pub host: String,
    pub path: String,
}

/// FinalTerm/iTerm shell integration marker (OSC 133).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc133Marker {
    PromptStart,
    CommandStart,
    CommandExecuted,
    CommandFinished,
}

/// Callbacks that capture the OSC sequences the screen model ignores and
/// answer the control sequences a program may wait on.
#[derive(Default)]
pub struct TermCallbacks {
    pub reported_cwd: Option<ReportedCwd>,
    pub markers: Vec<Osc133Marker>,
    pub title: Option<String>,
    /// Replies owed to the program on the other end (DSR cursor position and
    /// device status), drained after each parse and sent back to the session.
    /// Windows ConPTY asks for the cursor position right after the shell
    /// starts and withholds output until it hears back.
    pub responses: Vec<u8>,
}

impl Callbacks for TermCallbacks {
    fn set_window_title(&mut self, _screen: &mut vt100::Screen, title: &[u8]) {
        self.title = Some(String::from_utf8_lossy(title).into_owned());
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        if i1.is_some() || i2.is_some() {
            return;
        }
        let first = params
            .first()
            .and_then(|param| param.first().copied())
            .unwrap_or(0);
        match (c, first) {
            // DSR: report the cursor position, 1-based, as `CSI row ; col R`.
            ('n', 6) => {
                let (row, col) = screen.cursor_position();
                self.responses
                    .extend_from_slice(format!("\x1b[{};{}R", row + 1, col + 1).as_bytes());
            }
            // DSR: report that the terminal is operating normally.
            ('n', 5) => self.responses.extend_from_slice(b"\x1b[0n"),
            _ => {}
        }
    }

    fn unhandled_osc(&mut self, _screen: &mut vt100::Screen, params: &[&[u8]]) {
        let Some(code) = params.first() else {
            return;
        };
        let payload = params[1..]
            .iter()
            .map(|part| String::from_utf8_lossy(part))
            .collect::<Vec<_>>()
            .join(";");
        match *code {
            b"7" => {
                if let Some(cwd) = parse_osc7(&payload) {
                    self.reported_cwd = Some(cwd);
                }
            }
            b"1337" => {
                if let Some(cwd) = parse_osc1337(&payload) {
                    self.reported_cwd = Some(cwd);
                }
            }
            b"9" => {
                if let Some(cwd) = parse_osc9(&payload) {
                    self.reported_cwd = Some(cwd);
                }
            }
            b"133" => {
                if let Some(marker) = parse_osc133(&payload) {
                    self.markers.push(marker);
                }
            }
            _ => {}
        }
    }
}

/// OSC 7 payload `file://host/path` (Terminal.app, WezTerm, fish, …).
pub fn parse_osc7(data: &str) -> Option<ReportedCwd> {
    let rest = data.strip_prefix("file://")?;
    let slash = rest.find('/')?;
    let host = rest[..slash].to_string();
    let path = percent_decode(&rest[slash..]);
    Some(ReportedCwd { host, path })
}

/// OSC 1337 payload `CurrentDir=path` (iTerm2 shell integration).
pub fn parse_osc1337(data: &str) -> Option<ReportedCwd> {
    let path = data.strip_prefix("CurrentDir=")?;
    if path.is_empty() {
        None
    } else {
        Some(ReportedCwd {
            host: String::new(),
            path: path.to_string(),
        })
    }
}

/// OSC 9 payload `9;path` (ConEmu / Windows Terminal), quotes optional.
pub fn parse_osc9(data: &str) -> Option<ReportedCwd> {
    let rest = data.strip_prefix("9;")?;
    let path = if rest.len() >= 2 && rest.starts_with('"') && rest.ends_with('"') {
        &rest[1..rest.len() - 1]
    } else {
        rest
    };
    if path.is_empty() {
        None
    } else {
        Some(ReportedCwd {
            host: String::new(),
            path: path.to_string(),
        })
    }
}

/// OSC 133 payload: the marker letter followed by optional `;` fields.
pub fn parse_osc133(data: &str) -> Option<Osc133Marker> {
    match data.split(';').next()? {
        "A" => Some(Osc133Marker::PromptStart),
        "B" => Some(Osc133Marker::CommandStart),
        "C" => Some(Osc133Marker::CommandExecuted),
        "D" => Some(Osc133Marker::CommandFinished),
        _ => None,
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// `ESC ] 3008 ;` opens the systemd hierarchical context sequence (UAPI.15)
/// that systemd 258+ prints from shell prompts and from `sudo`/PAM on every
/// privilege change. Ubuntu 26.04 ships it by default. The sequence ends in
/// `ST` (`ESC \`), which some byte-level scanners mistake for an unterminated
/// OSC and then swallow all later output; stripping it before parsing keeps
/// the prompt and keyboard echo visible.
const OSC3008_PREFIX: &[u8] = b"\x1b]3008;";
const OSC3008_MAX: usize = 64 * 1024;

#[derive(Default)]
struct SystemdOscFilter {
    pending: Vec<u8>,
}

impl SystemdOscFilter {
    /// Returns the bytes that belong to the terminal and the payloads of any
    /// complete OSC 3008 sequences found in the same chunk.
    fn filter(&mut self, bytes: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>) {
        if bytes.is_empty() {
            return (Vec::new(), Vec::new());
        }
        self.pending.extend_from_slice(bytes);
        let mut out = Vec::with_capacity(self.pending.len());
        let mut payloads = Vec::new();
        loop {
            let Some(start) = find_bytes(&self.pending, OSC3008_PREFIX) else {
                let keep = partial_prefix_len(&self.pending, OSC3008_PREFIX);
                let emit = self.pending.len() - keep;
                out.extend(self.pending.drain(..emit));
                break;
            };
            if start > 0 {
                out.extend(self.pending.drain(..start));
            }
            let data = OSC3008_PREFIX.len();
            let Some((end, next)) = osc_end(&self.pending, data) else {
                if self.pending.len() > OSC3008_MAX {
                    self.pending.clear();
                }
                break;
            };
            payloads.push(self.pending[data..end].to_vec());
            self.pending.drain(..next);
        }
        (out, payloads)
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn partial_prefix_len(pending: &[u8], prefix: &[u8]) -> usize {
    let max = pending.len().min(prefix.len() - 1);
    (1..=max)
        .rev()
        .find(|&length| pending[pending.len() - length..] == prefix[..length])
        .unwrap_or(0)
}

fn osc_end(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut index = from;
    while index < bytes.len() {
        if bytes[index] == 0x07 {
            return Some((index, index + 1));
        }
        if bytes[index] == 0x1b && bytes.get(index + 1) == Some(&b'\\') {
            return Some((index, index + 2));
        }
        if bytes[index] == 0x9c {
            return Some((index, index + 1));
        }
        index += 1;
    }
    None
}

/// One context announced by systemd's OSC 3008 (`UAPI.15`). Shells, commands,
/// SSH logins, containers and `sudo` sessions each open and close one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalContext {
    pub id: String,
    /// `shell`, `command`, `session`, `ssh`, `container`, … (from `type=`).
    pub kind: String,
    pub user: Option<String>,
    pub target_user: Option<String>,
    pub hostname: Option<String>,
    pub cwd: Option<String>,
    pub comm: Option<String>,
}

impl TerminalContext {
    /// True for a context that acquired privileges (`sudo`/`run0`), which the
    /// UI marks in a warning colour.
    pub fn is_elevated(&self) -> bool {
        self.kind == "elevate"
            || self.target_user.as_deref() == Some("root")
            || matches!(self.comm.as_deref(), Some("sudo" | "run0" | "su"))
    }

    /// Compact `user@host: cwd` line for the context badge.
    pub fn label(&self) -> String {
        let user = self.target_user.as_deref().or(self.user.as_deref());
        let mut label = String::new();
        if let Some(user) = user {
            label.push_str(user);
            if let Some(host) = &self.hostname {
                label.push('@');
                label.push_str(host);
            }
        } else if let Some(host) = &self.hostname {
            label.push_str(host);
        }
        if let Some(cwd) = &self.cwd {
            if !label.is_empty() {
                label.push_str("  ");
            }
            label.push_str(cwd);
        }
        if label.is_empty()
            && let Some(comm) = &self.comm
        {
            label.push_str(comm);
        }
        label
    }
}

pub struct TerminalView {
    pub parser: vt100::Parser<TermCallbacks>,
    pub cols: u16,
    pub rows: u16,
    scrollback: usize,
    /// Streaming decoder so a multi-byte character split across two reads is
    /// not replaced twice; rebuilt whenever the encoding changes.
    decoder: Option<encoding_rs::Decoder>,
    /// When each buffer line was written, keyed by absolute buffer row.
    line_times: BTreeMap<usize, i64>,
    last_line_mark: usize,
    /// Scrollback length as of the last `process`, for rendering.
    scrollback_total: usize,
    /// Removes systemd's OSC 3008 context sequences before parsing.
    osc_filter: SystemdOscFilter,
    /// Contexts opened by OSC 3008, innermost last.
    contexts: Vec<TerminalContext>,
}

impl TerminalView {
    pub fn new(cols: u16, rows: u16, encoding: Option<&str>, scrollback: usize) -> Self {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let scrollback = scrollback.min(200_000);
        Self {
            parser: vt100::Parser::new_with_callbacks(
                NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN),
                NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN),
                scrollback,
                TermCallbacks::default(),
            ),
            cols,
            rows,
            scrollback,
            decoder: encoding.and_then(|label| match Encoding::for_label(label.as_bytes()) {
                Some(encoding) if encoding != encoding_rs::UTF_8 => {
                    Some(encoding.new_decoder_without_bom_handling())
                }
                Some(_) => None,
                None => {
                    edgeterm_core::log_error!(
                        "EdgeTerm: unknown terminal encoding label {label}; using UTF-8"
                    );
                    None
                }
            }),
            line_times: BTreeMap::new(),
            last_line_mark: 0,
            scrollback_total: 0,
            osc_filter: SystemdOscFilter::default(),
            contexts: Vec::new(),
        }
    }

    /// Remembers a new scrollback limit. `vt100` fixes the limit when the
    /// parser is built, so a session without history adopts the limit at
    /// once, while an open session with history keeps its buffer until it is
    /// reopened. Returns whether the running terminal now uses the limit.
    pub fn set_scrollback_limit(&mut self, scrollback: usize) -> bool {
        let limit = scrollback.min(200_000);
        if limit == self.scrollback {
            return true;
        }
        if self.parser.screen().scrollback() == 0 && self.line_times.is_empty() {
            self.scrollback = limit;
            self.parser = vt100::Parser::new_with_callbacks(
                NonZeroU16::new(self.rows).unwrap_or(NonZeroU16::MIN),
                NonZeroU16::new(self.cols).unwrap_or(NonZeroU16::MIN),
                self.scrollback,
                TermCallbacks::default(),
            );
            true
        } else {
            false
        }
    }

    /// The latest working-directory report, consuming it.
    pub fn take_cwd(&mut self) -> Option<ReportedCwd> {
        self.parser.callbacks_mut().reported_cwd.take()
    }

    /// OSC 133 markers seen since the last call.
    pub fn take_markers(&mut self) -> Vec<Osc133Marker> {
        std::mem::take(&mut self.parser.callbacks_mut().markers)
    }

    /// The latest window title reported by the program, consuming it.
    pub fn take_title(&mut self) -> Option<String> {
        self.parser.callbacks_mut().title.take()
    }

    /// Terminal replies owed to the program, in arrival order, consuming them.
    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.parser.callbacks_mut().responses)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.parser.screen_mut().set_size(
            NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN),
            NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN),
        );
    }

    fn apply_osc3008(&mut self, payload: &[u8]) {
        let text = String::from_utf8_lossy(payload);
        let mut parts = text.split(';');
        let first = parts.next().unwrap_or("");
        let (closing, id) = if let Some(id) = first.strip_prefix("start=") {
            (false, id)
        } else if let Some(id) = first.strip_prefix("end=") {
            (true, id)
        } else {
            return;
        };
        if closing {
            self.contexts.retain(|context| context.id != id);
            return;
        }
        let field = |name: &str| -> Option<String> {
            text.split(';')
                .skip(1)
                .find_map(|part| part.strip_prefix(name))
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        let context = TerminalContext {
            id: id.to_string(),
            kind: field("type=").unwrap_or_default(),
            user: field("user="),
            target_user: field("targetuser="),
            hostname: field("hostname="),
            cwd: field("cwd="),
            comm: field("comm="),
        };
        if let Some(existing) = self.contexts.iter_mut().find(|item| item.id == context.id) {
            *existing = context;
        } else {
            self.contexts.push(context);
        }
    }

    /// The innermost shell command / privilege context reported through
    /// systemd's OSC 3008, if the session has announced one.
    pub fn current_context(&self) -> Option<&TerminalContext> {
        self.contexts.last()
    }

    /// Feeds output to the screen and returns the current scrollback total so
    /// callers can update their cached value without flipping the viewport again.
    pub fn process(&mut self, bytes: &[u8]) -> usize {
        let (filtered, contexts) = self.osc_filter.filter(bytes);
        for payload in contexts {
            self.apply_osc3008(&payload);
        }
        if !filtered.is_empty() {
            match self.decoder.as_mut() {
                None => self.parser.process(&filtered),
                Some(decoder) => {
                    // `decode_to_string` needs headroom in the destination, and
                    // keeps a partial character for the next read.
                    let mut decoded = String::with_capacity(filtered.len() * 3 + 16);
                    let _ = decoder.decode_to_string(&filtered, &mut decoded, false);
                    if !decoded.is_empty() {
                        self.parser.process(decoded.as_bytes());
                    }
                }
            }
        }
        self.stamp_lines()
    }

    /// Records the current time for every buffer line the last read filled in,
    /// mirroring the gutter timestamps in `terminal.ts`, and returns the
    /// scrollback total.
    fn stamp_lines(&mut self) -> usize {
        let now = chrono::Local::now().timestamp_millis();
        let total = self.total_scrollback();
        self.scrollback_total = total;
        let cursor_abs = total + self.parser.screen().cursor_position().0 as usize;
        let from = self.last_line_mark.min(cursor_abs);
        // A long paste may fill hundreds of rows; keep the walk bounded.
        for row in from.max(cursor_abs.saturating_sub(self.rows as usize + 8))..=cursor_abs {
            self.line_times.insert(row, now);
        }
        self.last_line_mark = cursor_abs;
        let oldest = cursor_abs.saturating_sub(50_000);
        if self
            .line_times
            .first_key_value()
            .is_some_and(|(row, _)| *row < oldest)
        {
            self.line_times = self.line_times.split_off(&oldest);
        }
        total
    }

    /// The time the line at `abs_row` was written, if it is still recorded.
    pub fn line_time(&self, abs_row: usize) -> Option<i64> {
        self.line_times.get(&abs_row).copied()
    }

    /// How many scrollback lines sat above the screen after the last output,
    /// readable through a shared reference while rendering.
    pub fn cached_scrollback(&self) -> usize {
        self.scrollback_total
    }

    /// How many lines sit above the visible screen right now.
    pub fn total_scrollback(&mut self) -> usize {
        let saved = self.parser.screen().scrollback();
        self.parser.screen_mut().set_scrollback(usize::MAX);
        let total = self.parser.screen().scrollback();
        self.parser.screen_mut().set_scrollback(saved);
        total
    }

    pub fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }

    pub fn scroll(&mut self, delta_lines: i32) {
        let current = self.parser.screen().scrollback() as i32;
        let next = (current + delta_lines).max(0) as usize;
        self.parser.screen_mut().set_scrollback(next);
    }

    pub fn scroll_to_bottom(&mut self) {
        self.parser.screen_mut().set_scrollback(0);
    }

    /// Moves the viewport `offset` lines above the live screen, clamped by
    /// the screen model to the available scrollback.
    pub fn set_scrollback_offset(&mut self, offset: usize) {
        self.parser.screen_mut().set_scrollback(offset);
    }

    /// How many lines above the live screen the viewport currently sits.
    pub fn scrollback_offset(&self) -> usize {
        self.parser.screen().scrollback()
    }

    pub fn clear(&mut self) {
        // Clear the buffer without replacing the parser: the shell still owns
        // the terminal modes it turned on (bracketed paste, alternate screen,
        // application cursor keys), and rebuilding the parser would lose them.
        self.parser.screen_mut().set_scrollback(0);
        self.parser.process(b"\x1b[H\x1b[2J\x1b[3J");
        self.line_times.clear();
        self.last_line_mark = 0;
    }

    /// The logical line under the cursor up to the cursor column, joining
    /// soft-wrapped rows, or `None` on the alternate screen.
    pub fn cursor_line_text(&self) -> Option<String> {
        let screen = self.parser.screen();
        if screen.alternate_screen() {
            return None;
        }
        let (cursor_row, cursor_col) = screen.cursor_position();
        // vt100 does not expose wrapped flags per row; take the cursor row
        // from column 0 up to the cursor.
        Some(row_text(screen, cursor_row, 0, cursor_col, self.cols))
    }

    /// Text of an absolute buffer selection. A soft-wrapped row continues the
    /// line above it, so only a real line end adds a newline.
    pub fn selection_text(&mut self, selection: Option<Selection>) -> String {
        let Some(((r1, c1), (r2, c2))) = selection else {
            return String::new();
        };
        let (start, end) = if (r1, c1) <= (r2, c2) {
            ((r1, c1), (r2, c2))
        } else {
            ((r2, c2), (r1, c1))
        };
        let rows = self.buffer_rows();
        if rows.is_empty() {
            return String::new();
        }
        let last = rows.len().saturating_sub(1);
        let start_row = start.0.min(last);
        let end_row = end.0.min(last);
        let cols = self.cols;
        let mut out = String::new();
        for (row, (chars, wrapped)) in rows.iter().enumerate().take(end_row + 1).skip(start_row) {
            let from = if row == start.0 { start.1 } else { 0 };
            let to = if row == end.0 {
                end.1
            } else {
                cols.saturating_sub(1)
            };
            let mut line: String = chars
                .iter()
                .filter(|(_, col)| *col >= from && *col <= to)
                .map(|(ch, _)| *ch)
                .collect();
            if row == end_row {
                while line.ends_with(' ') {
                    line.pop();
                }
            }
            out.push_str(&line);
            if row != end_row && !*wrapped {
                out.push('\n');
            }
        }
        out
    }

    /// Text of an absolute row between two inclusive columns, when that row is
    /// on the visible screen.
    pub fn visible_row_text(
        &self,
        abs_row: usize,
        scrollback_len: usize,
        from: u16,
        to: u16,
    ) -> Option<String> {
        let screen = self.parser.screen();
        let top = scrollback_len.saturating_sub(screen.scrollback());
        let row = abs_row.checked_sub(top)?;
        if row >= self.rows as usize {
            return None;
        }
        Some(row_text(screen, row as u16, from, to, self.cols))
    }

    /// The word (or the whole logical line) around an absolute cell, used by
    /// double and triple click.
    pub fn word_span(&mut self, row: usize, col: u16, whole_line: bool) -> Option<Selection> {
        let rows = self.buffer_rows();
        let (chars, _) = rows.get(row)?;
        let mut first = row;
        while first > 0 && rows.get(first - 1).map(|(_, w)| *w).unwrap_or(false) {
            first -= 1;
        }
        let mut last = row;
        while rows.get(last).map(|(_, w)| *w).unwrap_or(false) && last + 1 < rows.len() {
            last += 1;
        }
        if whole_line {
            let end_col = rows
                .get(last)
                .and_then(|(chars, _)| chars.last().map(|(_, col)| col.saturating_add(1)))
                .unwrap_or(0);
            return Some(((first, 0), (last, end_col.max(1))));
        }
        let is_word = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '-' || ch == '.';
        let at = |col: u16| -> Option<char> {
            let index = chars.partition_point(|(_, cell_col)| *cell_col < col);
            chars
                .get(index)
                .filter(|(_, cell_col)| *cell_col == col)
                .map(|(ch, _)| *ch)
        };
        let current = at(col)?;
        if !is_word(current) && !current.is_whitespace() {
            return Some(((row, col), (row, col.saturating_add(1))));
        }
        if current.is_whitespace() {
            return Some(((row, col), (row, col.saturating_add(1))));
        }
        let mut start = col;
        while start > 0 && at(start - 1).is_some_and(is_word) {
            start -= 1;
        }
        let max_col = chars.last().map(|(_, col)| *col).unwrap_or(col);
        let mut end = col;
        while end < max_col && at(end + 1).is_some_and(is_word) {
            end += 1;
        }
        Some(((row, start), (row, end.saturating_add(1))))
    }

    /// The buffer as rows of `(char, column)` pairs plus each row's soft-wrap
    /// flag, oldest first.
    fn buffer_rows(&mut self) -> Vec<(Vec<(char, u16)>, bool)> {
        let rows = self.rows as usize;
        let cols = self.cols;
        let saved = self.parser.screen().scrollback();
        self.parser.screen_mut().set_scrollback(usize::MAX);
        let scrollback_len = self.parser.screen().scrollback();

        let mut out: Vec<(Vec<(char, u16)>, bool)> = Vec::with_capacity(scrollback_len + rows);
        let mut start = 0usize;
        while start < scrollback_len {
            let take = rows.min(scrollback_len - start);
            self.parser
                .screen_mut()
                .set_scrollback(scrollback_len - start);
            let screen = self.parser.screen();
            for row in 0..take {
                let index = row as u16;
                out.push((
                    read_row_chars(screen, index, cols),
                    screen.row_wrapped(index),
                ));
            }
            start += take;
        }
        self.parser.screen_mut().set_scrollback(0);
        {
            let screen = self.parser.screen();
            for row in 0..rows {
                let index = row as u16;
                out.push((
                    read_row_chars(screen, index, cols),
                    screen.row_wrapped(index),
                ));
            }
        }
        self.parser.screen_mut().set_scrollback(saved);
        out
    }

    /// The logical line the cursor sits on, soft-wrapped rows joined and cut at
    /// the cursor, or `None` on the alternate screen or when the line started
    /// above the visible screen.
    pub fn cursor_logical_line(&self) -> Option<String> {
        let screen = self.parser.screen();
        if screen.alternate_screen() {
            return None;
        }
        let (cursor_row, cursor_col) = screen.cursor_position();
        let mut first = cursor_row;
        while first > 0 && screen.row_wrapped(first - 1) {
            first -= 1;
        }
        if first == 0 && screen.scrollback() > 0 {
            return None;
        }
        let mut text = String::new();
        for row in first..=cursor_row {
            let to = if row == cursor_row {
                cursor_col.min(self.cols.saturating_sub(1))
            } else {
                self.cols.saturating_sub(1)
            };
            text.push_str(&row_text(screen, row, 0, to, self.cols));
        }
        Some(text)
    }

    /// Total scrollback rows and total rows (scrollback + visible screen) in the buffer.
    pub fn buffer_metrics(&mut self) -> (usize, usize) {
        let saved = self.parser.screen().scrollback();
        self.parser.screen_mut().set_scrollback(usize::MAX);
        let scrollback_len = self.parser.screen().scrollback();
        self.parser.screen_mut().set_scrollback(saved);
        (scrollback_len, scrollback_len + self.rows as usize)
    }

    /// Every line of the buffer, scrollback included, with soft-wrapped rows
    /// joined exactly as they were written. Test-only helper.
    #[cfg(test)]
    pub fn buffer_text(&mut self) -> String {
        let rows = self.buffer_rows();
        let mut out = String::new();
        for (row, (chars, wrapped)) in rows.iter().enumerate() {
            out.extend(chars.iter().map(|(ch, _)| *ch));
            let blank = chars.is_empty();
            if !*wrapped {
                out.push('\n');
            }
            if row + 1 == rows.len() && blank {
                out.pop();
            }
        }
        while out.ends_with('\n') {
            out.pop();
        }
        out
    }

    #[cfg(test)]
    pub fn visible_text(&self) -> String {
        let screen = self.parser.screen();
        let mut out = String::new();
        for row in 0..self.rows {
            for col in 0..self.cols {
                if let Some(cell) = screen.cell(row, col) {
                    out.push_str(cell.contents());
                }
            }
            out.push('\n');
        }
        out
    }

    /// Absolute row index corresponding to the first row of the current viewport.
    pub fn visible_top_abs(&self, scrollback_len: usize) -> usize {
        scrollback_len.saturating_sub(self.parser.screen().scrollback())
    }

    /// Scrolls so that `[start_abs, end_abs]` falls within the visible screen when possible.
    pub fn reveal_abs_range(&mut self, start_abs: usize, end_abs: usize, scrollback_len: usize) {
        let rows = self.rows as usize;
        let mut top = self.visible_top_abs(scrollback_len);
        if start_abs < top {
            top = start_abs;
        }
        if end_abs >= top + rows {
            top = end_abs.saturating_add(1).saturating_sub(rows);
        }
        if start_abs < top {
            top = start_abs;
        }
        let top = top.min(scrollback_len);
        self.parser
            .screen_mut()
            .set_scrollback(scrollback_len.saturating_sub(top));
    }

    /// Searches the full buffer (scrollback + visible screen) and maps results back to absolute rows/columns.
    #[cfg(test)]
    pub fn search_buffer(
        &mut self,
        query: &str,
        options: FindOptions,
        scope: Option<FindScope>,
    ) -> Result<(Vec<FindMatch>, usize, usize), String> {
        let (matches, total_rows, scrollback_len, _) =
            self.search_buffer_with_navigation(query, options, scope, None)?;
        Ok((matches, total_rows, scrollback_len))
    }

    /// Searches once and, when navigation is requested, also selects the next
    /// (or previous) match past the highlight cap on the same snapshot.
    pub fn search_buffer_with_navigation(
        &mut self,
        query: &str,
        options: FindOptions,
        scope: Option<FindScope>,
        navigation: Option<(Option<(usize, u16)>, bool)>,
    ) -> Result<(Vec<FindMatch>, usize, usize, Option<FindMatch>), String> {
        let snapshot = self.build_snapshot();
        if let Some((from, forward)) = navigation {
            let mut matches = Vec::new();
            let mut raw_spans = 0usize;
            let mut first: Option<FindMatch> = None;
            let mut last: Option<FindMatch> = None;
            let mut candidate: Option<FindMatch> = None;
            find::scan_matches(&snapshot.text, query, options, |span| {
                let in_page = raw_spans < find::SEARCH_HIGHLIGHT_LIMIT;
                raw_spans += 1;
                let Some(matched) = snapshot.to_match(span, scope) else {
                    return true;
                };
                if in_page {
                    matches.push(matched.clone());
                }
                if first.is_none() {
                    first = Some(matched.clone());
                }
                match (from, forward) {
                    (Some(position), true) => {
                        if matched.start >= position && candidate.is_none() {
                            candidate = Some(matched.clone());
                        }
                    }
                    (Some(position), false) => {
                        if matched.start < position {
                            candidate = Some(matched.clone());
                        }
                    }
                    (None, _) => {}
                }
                last = Some(matched);
                true
            })?;
            let next = match (from, forward) {
                (Some(_), true) => candidate.or(first),
                (Some(_), false) => candidate.or(last),
                (None, true) => first,
                (None, false) => last,
            };
            return Ok((matches, snapshot.total_rows, snapshot.scrollback_len, next));
        }
        let spans = find::find_matches(&snapshot.text, query, options)?;
        let matches = spans
            .into_iter()
            .filter_map(|span| snapshot.to_match(span, scope))
            .collect();
        Ok((matches, snapshot.total_rows, snapshot.scrollback_len, None))
    }

    fn build_snapshot(&mut self) -> BufferSnapshot {
        let rows = self.rows as usize;
        let cols = self.cols;
        let saved = self.parser.screen().scrollback();
        self.parser.screen_mut().set_scrollback(usize::MAX);
        let scrollback_len = self.parser.screen().scrollback();

        let mut row_chars: Vec<Vec<(char, u16)>> = Vec::with_capacity(scrollback_len + rows);
        let mut row_wrapped: Vec<bool> = Vec::with_capacity(scrollback_len + rows);
        let mut start = 0usize;
        while start < scrollback_len {
            let take = rows.min(scrollback_len - start);
            let offset = scrollback_len - start;
            self.parser.screen_mut().set_scrollback(offset);
            let screen = self.parser.screen();
            for row in 0..take {
                row_chars.push(read_row_chars(screen, row as u16, cols));
                row_wrapped.push(screen.row_wrapped(row as u16));
            }
            start += take;
        }
        self.parser.screen_mut().set_scrollback(0);
        {
            let screen = self.parser.screen();
            for row in 0..rows {
                row_chars.push(read_row_chars(screen, row as u16, cols));
                row_wrapped.push(screen.row_wrapped(row as u16));
            }
        }
        self.parser.screen_mut().set_scrollback(saved);

        let total_rows = row_chars.len();
        let mut text = String::new();
        let mut char_pos: Vec<(usize, u16)> = Vec::new();
        let mut byte_to_char: Vec<usize> = Vec::new();
        for (row, (chars, wrapped)) in row_chars.into_iter().zip(row_wrapped).enumerate() {
            for (ch, col) in chars {
                let char_index = char_pos.len();
                char_pos.push((row, col));
                for _ in 0..ch.len_utf8() {
                    byte_to_char.push(char_index);
                }
                text.push(ch);
            }
            // A soft-wrapped row continues the same logical line, so joins
            // inside it must not look like line breaks to find or to `^`/`$`.
            if !wrapped && row + 1 < total_rows {
                let char_index = char_pos.len();
                char_pos.push((row, cols));
                for _ in 0..'\n'.len_utf8() {
                    byte_to_char.push(char_index);
                }
                text.push('\n');
            }
        }
        byte_to_char.push(char_pos.len());
        BufferSnapshot {
            text,
            char_pos,
            byte_to_char,
            cols,
            total_rows,
            scrollback_len,
        }
    }

    pub fn render_rows(
        &self,
        theme: &Theme,
        cursor_visible: bool,
        cursor_shape: CursorShape,
        find: Option<&FindHighlight>,
        selection: Option<Selection>,
        scrollback_len: usize,
    ) -> Vec<Vec<Run>> {
        let screen = self.parser.screen();
        // Decorations belong to the normal buffer; full-screen programs paint
        // their own background on the alternate screen.
        let decorations = !screen.alternate_screen();
        let (cursor_row, cursor_col) = screen.cursor_position();
        let hide_cursor = screen.hide_cursor() || !cursor_visible;
        let sel = selection.map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
        let top_abs = scrollback_len.saturating_sub(screen.scrollback());
        let (find_match_color, find_active_color, find_scope_color) = find_colors(theme);
        let mut rows = Vec::with_capacity(self.rows as usize);
        // Scratch buffers reused across rows so a repaint does not allocate a
        // fresh marks/scope/semantic set for every line of every frame.
        let cols = self.cols as usize;
        let mut marks: Vec<u8> = vec![0; cols];
        let mut scope_cols: Vec<bool> = vec![false; cols];
        let mut row_text = String::with_capacity(cols * 2);
        let mut byte_to_col: Vec<usize> = Vec::with_capacity(cols * 2 + 1);
        let mut fg_sem: Vec<Option<(u32, bool)>> = vec![None; cols];
        let mut bg_sem: Vec<Option<u32>> = vec![None; cols];
        struct CachedCell<'a> {
            col: u16,
            cols: u16,
            contents: &'a str,
            fgcolor: vt100::Color,
            bgcolor: vt100::Color,
            bold: bool,
            italic: bool,
            underline: bool,
            inverse: bool,
        }
        let mut cells: Vec<CachedCell<'_>> = Vec::with_capacity(cols);
        for row in 0..self.rows {
            let abs_row = top_abs + row as usize;
            marks.fill(0);
            scope_cols.fill(false);
            row_text.clear();
            byte_to_col.clear();
            fg_sem.fill(None);
            bg_sem.fill(None);
            cells.clear();
            if let Some(highlight) = find {
                if let Some(segments) = highlight.rows.get(&abs_row) {
                    for (start_col, end_col, match_index) in segments {
                        let mark = if *match_index as i32 == highlight.active {
                            2
                        } else {
                            1
                        };
                        let end = (*end_col).min(self.cols) as usize;
                        let start = (*start_col as usize).min(self.cols as usize);
                        for mark_slot in marks.iter_mut().take(end).skip(start) {
                            if *mark_slot < mark {
                                *mark_slot = mark;
                            }
                        }
                    }
                }
                if let Some(((start_row, start_col), (end_row, end_col))) = highlight.scope
                    && abs_row >= start_row
                    && abs_row <= end_row
                {
                    let from = if abs_row == start_row { start_col } else { 0 };
                    let to = if abs_row == end_row {
                        end_col.min(self.cols)
                    } else {
                        self.cols
                    };
                    for col in from..to {
                        if let Some(slot) = scope_cols.get_mut(col as usize) {
                            *slot = true;
                        }
                    }
                }
            }
            // Semantic coloring reads the row's text, then maps byte ranges
            // back onto columns (wide glyphs and combining marks included).
            for col in 0..self.cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let contents = cell.contents();
                if contents.is_empty() {
                    row_text.push(' ');
                    byte_to_col.push(col as usize);
                } else {
                    for ch in contents.chars() {
                        row_text.push(ch);
                        for _ in 0..ch.len_utf8() {
                            byte_to_col.push(col as usize);
                        }
                    }
                }
                cells.push(CachedCell {
                    col,
                    cols: if cell.is_wide() { 2 } else { 1 },
                    contents,
                    fgcolor: cell.fgcolor(),
                    bgcolor: cell.bgcolor(),
                    bold: cell.bold(),
                    italic: cell.italic(),
                    underline: cell.underline(),
                    inverse: cell.inverse(),
                });
            }
            byte_to_col.push(cols);
            let trimmed_len = row_text.trim_end().len();
            row_text.truncate(trimmed_len);
            let mut band_color: Option<u32> = None;
            if !row_text.is_empty() {
                let semantic_text = if row == cursor_row {
                    match semantic::shell_prompt_end(&row_text) {
                        Some(end) => &row_text[..end],
                        None => "",
                    }
                } else {
                    row_text.as_str()
                };
                if !semantic_text.is_empty() {
                    let line = semantic::semantic_line(semantic_text, theme.term_bg, theme.mode);
                    band_color = line.band;
                    for range in &line.ranges {
                        let start = byte_to_col
                            .get(range.start)
                            .copied()
                            .unwrap_or(0)
                            .min(self.cols as usize);
                        let end = byte_to_col
                            .get(range.end)
                            .copied()
                            .unwrap_or(self.cols as usize)
                            .min(self.cols as usize);
                        for slot in start..end {
                            if let Some(background) = range.background {
                                bg_sem[slot] = Some(background);
                            }
                            fg_sem[slot] = Some((range.color, range.underline));
                        }
                    }
                }
            }

            let mut runs: Vec<Run> = Vec::new();
            for cell in &cells {
                let col = cell.col;
                let cell_cols = cell.cols;
                let contents = cell.contents;
                let semantic_paintable = cell.fgcolor == vt100::Color::Default
                    && cell.bgcolor == vt100::Color::Default
                    && !cell.inverse
                    && !cell.underline;
                let mut fg = resolve_color(cell.fgcolor, theme, true);
                let mut bg = resolve_color(cell.bgcolor, theme, false);
                let bold = cell.bold;
                let italic = cell.italic;
                let mut underline = cell.underline;
                if cell.inverse {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let mark = marks.get(col as usize).copied().unwrap_or(0);
                let marked = mark > 0;
                let scope_here = scope_cols.get(col as usize).copied().unwrap_or(false);
                let mut in_selection = false;
                if let Some(((sr, sc), (er, ec))) = sel {
                    let here = (abs_row, col);
                    in_selection = here >= (sr, sc) && here <= (er, ec);
                    if in_selection {
                        bg = theme.term_selection;
                    }
                }
                let is_cursor = !hide_cursor && row == cursor_row && col == cursor_col;
                let cursor_here = if is_cursor {
                    cursor_shape
                } else {
                    CursorShape::None
                };
                if decorations && semantic_paintable && !marked && !in_selection && !is_cursor {
                    let slot = col as usize;
                    if let Some(band) = band_color {
                        bg = band;
                    }
                    if let Some(background) = bg_sem.get(slot).and_then(|value| *value) {
                        bg = background;
                    }
                    if let Some((color, extra_underline)) =
                        fg_sem.get(slot).and_then(|value| *value)
                    {
                        fg = color;
                        if extra_underline {
                            underline = true;
                        }
                    }
                }
                if decorations
                    && scope_here
                    && !marked
                    && !in_selection
                    && !is_cursor
                    && cell.bgcolor == vt100::Color::Default
                {
                    bg = find_scope_color;
                }
                if marked {
                    bg = if mark == 2 {
                        find_active_color
                    } else {
                        find_match_color
                    };
                }
                if is_cursor && cursor_shape == CursorShape::Block {
                    bg = theme.term_cursor;
                    fg = theme.term_bg;
                }
                let style = {
                    let last = runs.last_mut();
                    if let Some(last) = last {
                        if last.fg == fg
                            && last.bg == bg
                            && last.bold == bold
                            && last.italic == italic
                            && last.underline == underline
                            && last.cursor == cursor_here
                        {
                            if contents.is_empty() {
                                last.text.push(' ');
                            } else {
                                last.text.push_str(contents);
                            }
                            last.cols += cell_cols;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if !style {
                    let text = if contents.is_empty() {
                        " ".to_string()
                    } else {
                        contents.to_string()
                    };
                    runs.push(Run {
                        text,
                        cols: cell_cols,
                        fg,
                        bg,
                        bold,
                        italic,
                        underline,
                        cursor: cursor_here,
                    });
                }
            }
            if runs.is_empty() {
                runs.push(Run {
                    text: " ".to_string(),
                    cols: 1,
                    fg: theme.term_fg,
                    bg: theme.term_bg,
                    bold: false,
                    italic: false,
                    underline: false,
                    cursor: CursorShape::None,
                });
            }
            rows.push(runs);
        }
        rows
    }
}

impl BufferSnapshot {
    fn to_match(&self, span: MatchSpan, scope: Option<FindScope>) -> Option<FindMatch> {
        let start_char = *self.byte_to_char.get(span.start)?;
        let end_char = *self.byte_to_char.get(span.end)?;
        if end_char <= start_char || end_char > self.char_pos.len() {
            return None;
        }
        let start_pos = self.char_pos[start_char];
        let last_pos = self.char_pos[end_char - 1];
        let end_pos = (last_pos.0, last_pos.1.saturating_add(1));
        if let Some((scope_start, scope_end)) = scope
            && (start_pos < scope_start || end_pos > scope_end)
        {
            return None;
        }
        let mut segments: Vec<FindSegment> = Vec::new();
        let mut index = start_char;
        while index < end_char {
            let (row, col) = self.char_pos[index];
            let mut last_col = col;
            let mut next = index + 1;
            while next < end_char && self.char_pos[next].0 == row {
                last_col = self.char_pos[next].1;
                next += 1;
            }
            if col < self.cols {
                segments.push(FindSegment {
                    row,
                    start_col: col,
                    end_col: last_col.saturating_add(1).min(self.cols),
                });
            }
            index = next;
        }
        if segments.is_empty() {
            return None;
        }
        Some(FindMatch {
            start: start_pos,
            end: end_pos,
            segments,
        })
    }
}

/// Text of `row` between two inclusive columns.
fn row_text(screen: &vt100::Screen, row: u16, from: u16, to: u16, cols: u16) -> String {
    let mut line = String::new();
    for col in from..=to.min(cols.saturating_sub(1)) {
        let Some(cell) = screen.cell(row, col) else {
            continue;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let text = cell.contents();
        if text.is_empty() {
            line.push(' ');
        } else {
            line.push_str(text);
        }
    }
    line
}

fn read_row_chars(screen: &vt100::Screen, row: u16, cols: u16) -> Vec<(char, u16)> {
    let mut chars: Vec<(char, u16)> = Vec::with_capacity(cols as usize);
    for col in 0..cols {
        let Some(cell) = screen.cell(row, col) else {
            continue;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let contents = cell.contents();
        if contents.is_empty() {
            chars.push((' ', col));
        } else {
            for ch in contents.chars() {
                chars.push((ch, col));
            }
        }
    }
    while matches!(chars.last(), Some((' ', _))) {
        chars.pop();
    }
    chars
}

fn find_colors(theme: &Theme) -> (u32, u32, u32) {
    match theme.mode {
        ThemeMode::Dark => (0x623315, 0x9e6a03, 0x2b2d30),
        ThemeMode::Light | ThemeMode::SerialxLight => (0xf5d3b0, 0xa8ac94, 0xe9e9e9),
        ThemeMode::SerialxDark => (0x623315, 0x9e6a03, 0x1b1e25),
    }
}

fn resolve_color(color: vt100::Color, theme: &Theme, is_fg: bool) -> u32 {
    match color {
        vt100::Color::Default => {
            if is_fg {
                theme.term_fg
            } else {
                theme.term_bg
            }
        }
        vt100::Color::Idx(index) => indexed_color(index, theme),
        vt100::Color::Rgb(r, g, b) => ((r as u32) << 16) | ((g as u32) << 8) | b as u32,
    }
}

fn indexed_color(index: u8, theme: &Theme) -> u32 {
    if index < 16 {
        return theme.ansi[index as usize];
    }
    if index < 232 {
        let i = index as u32 - 16;
        let r = i / 36;
        let g = (i % 36) / 6;
        let b = i % 6;
        let map = |v: u32| -> u32 { if v == 0 { 0 } else { 55 + v * 40 } };
        return (map(r) << 16) | (map(g) << 8) | map(b);
    }
    let gray = 8 + (index as u32 - 232) * 10;
    (gray << 16) | (gray << 8) | gray
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_osc_cwd_reports() {
        assert_eq!(
            parse_osc7("file://host/tmp/a%20b"),
            Some(ReportedCwd {
                host: "host".into(),
                path: "/tmp/a b".into(),
            })
        );
        assert_eq!(parse_osc7("not-a-url"), None);
        assert_eq!(
            parse_osc1337("CurrentDir=/home/user"),
            Some(ReportedCwd {
                host: String::new(),
                path: "/home/user".into(),
            })
        );
        assert_eq!(parse_osc1337("CurrentDir="), None);
        assert_eq!(
            parse_osc9("9;\"C:\\Users\""),
            Some(ReportedCwd {
                host: String::new(),
                path: "C:\\Users".into(),
            })
        );
        assert_eq!(parse_osc9("7;/x"), None);
    }

    #[test]
    fn parses_osc_133_markers() {
        assert_eq!(parse_osc133("A"), Some(Osc133Marker::PromptStart));
        assert_eq!(parse_osc133("B"), Some(Osc133Marker::CommandStart));
        assert_eq!(parse_osc133("C;aid=1"), Some(Osc133Marker::CommandExecuted));
        assert_eq!(parse_osc133("D;0"), Some(Osc133Marker::CommandFinished));
        assert_eq!(parse_osc133("Z"), None);
    }

    #[test]
    fn parser_callbacks_capture_cwd_and_markers() {
        let mut view = TerminalView::new(20, 4, None, 10);
        view.process(b"\x1b]7;file://box/tmp/work\x07$ ");
        assert_eq!(
            view.take_cwd(),
            Some(ReportedCwd {
                host: "box".into(),
                path: "/tmp/work".into(),
            })
        );
        assert_eq!(view.take_cwd(), None);
        view.process(b"\x1b]133;C\x07ls\r\n\x1b]133;D;0\x07");
        assert_eq!(
            view.take_markers(),
            vec![Osc133Marker::CommandExecuted, Osc133Marker::CommandFinished]
        );
        assert!(view.visible_text().contains("$ ls"));
    }

    #[test]
    fn answers_cursor_position_queries() {
        let mut view = TerminalView::new(20, 4, None, 10);
        // Windows ConPTY sends this before its first frame and waits for the
        // reply; a terminal that stays silent leaves the shell looking blank.
        view.process(b"\x1b[6n");
        assert_eq!(view.take_responses(), b"\x1b[1;1R");
        assert!(view.take_responses().is_empty());
        view.process(b"\x1b[3;5H\x1b[6n");
        assert_eq!(view.take_responses(), b"\x1b[3;5R");
        view.process(b"\x1b[5n");
        assert_eq!(view.take_responses(), b"\x1b[0n");
        // An unrelated CSI is left alone.
        view.process(b"\x1b[2n\x1b[?6n");
        assert!(view.take_responses().is_empty());
    }

    #[test]
    fn answers_a_cursor_position_query_split_across_reads() {
        let mut view = TerminalView::new(20, 4, None, 10);
        view.process(b"\x1b[");
        assert!(view.take_responses().is_empty());
        view.process(b"6n");
        assert_eq!(view.take_responses(), b"\x1b[1;1R");
    }

    #[test]
    fn selection_text_joins_soft_wrapped_rows() {
        let mut view = TerminalView::new(10, 4, None, 20);
        view.process(b"abcdefghijklmnop\r\nnext\r\n");
        let (scrollback_len, _) = view.buffer_metrics();
        let top = view.visible_top_abs(scrollback_len);
        // The first logical line wraps onto two rows; selecting it must not
        // insert a line break where the terminal wrapped.
        let text = view.selection_text(Some(((top, 0), (top + 1, 9))));
        assert_eq!(text, "abcdefghijklmnop");
        let both = view.selection_text(Some(((top, 0), (top + 2, 4))));
        assert_eq!(both, "abcdefghijklmnop\nnext");
    }

    #[test]
    fn buffer_text_reaches_into_the_scrollback() {
        let mut view = TerminalView::new(20, 3, None, 50);
        for index in 0..10 {
            view.process(format!("line{index}\r\n").as_bytes());
        }
        let text = view.buffer_text();
        assert!(text.starts_with("line0"));
        assert!(text.contains("line9"));
        assert_eq!(text.lines().count(), 10);
    }

    #[test]
    fn streaming_decoder_keeps_split_multibyte_characters() {
        let mut view = TerminalView::new(20, 3, Some("gbk"), 10);
        // U+4E2D is 0xD6 0xD0 in GBK; split it across two reads.
        view.process(&[0xD6]);
        view.process(&[0xD0]);
        assert!(view.visible_text().contains('中'));
        assert!(!view.visible_text().contains('\u{fffd}'));
    }

    #[test]
    fn word_span_selects_words_and_lines() {
        let mut view = TerminalView::new(20, 3, None, 10);
        view.process(b"git checkout main\r\n");
        let (scrollback_len, _) = view.buffer_metrics();
        let row = view.visible_top_abs(scrollback_len);
        let word = view.word_span(row, 5, false).unwrap();
        assert_eq!((word.0).1, 4);
        assert_eq!((word.1).1, 12);
        let line = view.word_span(row, 5, true).unwrap();
        assert_eq!((line.0).1, 0);
        assert_eq!((line.1).1, 17);
    }

    #[test]
    fn searches_scrollback_with_options_and_scope() {
        let mut view = TerminalView::new(20, 4, None, 10);
        for index in 0..6 {
            view.process(format!("row{index} alpha\r\n").as_bytes());
        }
        view.process(b"alpha beta\r\n");
        let (scrollback_len, total_rows) = view.buffer_metrics();
        assert!(scrollback_len > 0);

        let (matches, total, sb_len) = view
            .search_buffer("alpha", FindOptions::default(), None)
            .unwrap();
        assert_eq!(total, total_rows);
        assert_eq!(sb_len, scrollback_len);
        assert_eq!(matches.len(), 7);
        assert!(matches.iter().any(|m| m.segments[0].row < scrollback_len));
        assert_eq!(matches[0].segments[0].start_col, 5);
        assert_eq!(matches[0].segments[0].end_col, 10);

        let case_sensitive = FindOptions {
            case_sensitive: true,
            ..Default::default()
        };
        assert_eq!(
            view.search_buffer("ALPHA", case_sensitive, None)
                .unwrap()
                .0
                .len(),
            0
        );
        let whole_word = FindOptions {
            whole_word: true,
            ..Default::default()
        };
        assert_eq!(
            view.search_buffer("alpha", whole_word, None)
                .unwrap()
                .0
                .len(),
            7
        );

        let target = &matches[1];
        let scoped = view
            .search_buffer(
                "alpha",
                FindOptions::default(),
                Some((target.start, target.end)),
            )
            .unwrap()
            .0;
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].start, target.start);

        let highlight = build_find_highlight(&matches, 0, None);
        assert_eq!(highlight.rows.len(), 7);
        let first_row = matches[0].segments[0].row;
        view.reveal_abs_range(first_row, first_row, sb_len);
        assert!(view.visible_top_abs(sb_len) <= first_row);
        assert!(first_row < view.visible_top_abs(sb_len) + view.rows as usize);
    }

    #[test]
    fn navigation_scans_past_highlight_cap_on_one_snapshot() {
        let mut view = TerminalView::new(10, 3, None, 2000);
        for _ in 0..1100 {
            view.process(b"x\r\n");
        }
        let (matches, _, _, next) = view
            .search_buffer_with_navigation("x", FindOptions::default(), None, Some((None, true)))
            .unwrap();
        assert_eq!(matches.len(), crate::find::SEARCH_HIGHLIGHT_LIMIT);
        assert_eq!(next.unwrap().start, matches[0].start);
        let after_cap = (Some(matches[matches.len() - 1].end), true);
        let (_, _, _, next) = view
            .search_buffer_with_navigation("x", FindOptions::default(), None, Some(after_cap))
            .unwrap();
        assert!(next.unwrap().start >= matches[matches.len() - 1].end);
    }

    #[test]
    fn scrollback_limit_only_rebuilds_a_terminal_without_history() {
        let mut view = TerminalView::new(10, 3, None, 10);
        assert!(view.set_scrollback_limit(100));
        assert_eq!(view.scrollback, 100);
        view.process(b"hello\r\n");
        assert!(!view.set_scrollback_limit(1000));
        assert_eq!(view.scrollback, 100);
    }

    #[test]
    fn strips_systemd_osc3008_even_when_split() {
        let mut view = TerminalView::new(40, 4, None, 100);
        let sequence = b"\x1b]3008;start=2141;user=root;hostname=ubuntu;type=shell\x1b\\";
        let (head, tail) = sequence.split_at(12);
        view.process(head);
        view.process(tail);
        view.process(b"user@ubuntu:~$ ");
        let text = view.visible_text();
        assert!(text.contains("user@ubuntu:~$"), "got {text:?}");
        assert!(!text.contains("3008"), "got {text:?}");
        let mut edge = TerminalView::new(40, 4, None, 100);
        edge.process(b"\x1b]3008;start=2141;user=root;hostname=ubuntu;type=shell\x1b\\after");
        assert!(edge.visible_text().contains("after"));
        assert!(!edge.visible_text().contains("3008"));
        let context = edge.current_context().expect("context parsed");
        assert_eq!(context.id, "2141");
        assert_eq!(context.kind, "shell");
        assert_eq!(context.user.as_deref(), Some("root"));
        assert_eq!(context.hostname.as_deref(), Some("ubuntu"));
        let mut elevated = TerminalView::new(40, 4, None, 100);
        elevated.process(
            b"\x1b]3008;start=abc;type=session;user=dev;hostname=box;targetuser=root;comm=sudo\x1b\\",
        );
        assert!(elevated.current_context().is_some_and(|c| c.is_elevated()));
        elevated.process(b"\x1b]3008;end=abc\x1b\\");
        assert!(elevated.current_context().is_none());
    }
}
