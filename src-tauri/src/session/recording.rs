//! Session recording: terminal output written to a `.log` file as it arrives.
//!
//! A profile with `record` set gets one file per connection, opened by
//! `Recorder::start` when the session comes up and closed when the session
//! ends. Two recording formats are supported (`RecordingFormat`, issue #142):
//!
//! - `RecordingFormat::Text` (the default): decodes the byte stream with the
//!   profile's character encoding (`UTF-8`, `GBK`, `Big5`, `Shift_JIS`, …),
//!   strips VT/ANSI escape sequences, resolves in-line backspace and
//!   carriage-return edits, and writes clean UTF-8 text between the header
//!   and trailer lines so `.log` files open legibly in any text editor.
//! - `RecordingFormat::Raw`: writes the original byte stream untouched —
//!   escape sequences included, so `cat` replays it in a terminal — encoding
//!   the header and trailer in the session's own encoding so a non-UTF-8 raw
//!   capture never mixes two encodings in one file.
//!
//! Only output is recorded; keystrokes reach the file through the far end's
//! echo, so a password typed without echo never lands in it.
//!
//! Writing happens on a thread of its own: the session's read loop (a pty
//! thread, the SSH task, the serial owner thread) only pushes the chunk on
//! a channel and goes back to reading, so a slow disk never stalls the
//! terminal. Every batch is flushed to the OS as soon as the channel is
//! drained, so an application exit loses nothing that was already on
//! screen. A write failure (disk full, folder removed) stops the recording
//! and is logged once; the session itself carries on.

use std::fs::{self, File};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use chrono::{DateTime, Local};
use encoding_rs::{CoderResult, Decoder, Encoding, UTF_8};

use super::encoding;
use crate::error::{AppError, Result};
use crate::model::{RecordingFormat, SessionProfile};
use crate::store;

/// Extension of every recording.
const EXTENSION: &str = "log";
/// Longest profile name kept in a file name, so a path stays well inside
/// every platform's limits with the time stamp and a counter added.
const MAX_STEM_CHARS: usize = 64;
/// How many same-second recordings of one profile are told apart by a
/// counter before giving up; more than that is not a real situation.
const MAX_SAME_SECOND: u32 = 1000;
/// Safety cap on an unterminated OSC / DCS / APC control string so a
/// malformed sequence cannot swallow subsequent terminal output forever.
const MAX_CONTROL_STRING_CHARS: usize = 4096;

/// Where recordings go when the profile names no folder: next to the
/// configuration in a portable copy, otherwise a folder of the user's
/// Documents (their home when the platform has none), which is where a
/// person looks for a file they made rather than the hidden config dir.
pub fn default_dir() -> PathBuf {
    if let Some(data) = store::portable_data_dir() {
        return data.join("recordings");
    }
    dirs::document_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("EdgeTerm Recordings")
}

/// One recording in progress. Dropping it ends the recording: the writer
/// thread flushes any pending text, writes the trailer, and exits.
pub struct Recorder {
    tx: Sender<Vec<u8>>,
}

impl Recorder {
    /// Opens the recording for session `id` in the profile's folder (or the
    /// default one) and starts the thread that writes it. An unusable folder
    /// or file is an error rather than a silently unrecorded session: the
    /// user asked for the file and would only find out it was missing later.
    pub fn start(id: &str, profile: &SessionProfile) -> Result<Recorder> {
        let dir = profile
            .record_dir
            .as_deref()
            .map(str::trim)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_dir);
        let now = Local::now();
        fs::create_dir_all(&dir).map_err(|e| {
            AppError::new(format!(
                "cannot create the recording folder {}: {e}",
                dir.display()
            ))
        })?;
        let (path, file) = create_file(&dir, &file_stem(&profile.name), &now)?;

        let format = profile.record_format.unwrap_or_default();
        let session_encoding = encoding::terminal_encoding(profile);
        let dash = banner_dash(format, session_encoding);
        let header_text = format!(
            "==== EdgeTerm: {} ({} {}) {dash} recording started {} ====\r\n",
            profile.name,
            profile.protocol(),
            profile.address(),
            stamp(&now)
        );
        let header = encode_banner(format, session_encoding, &header_text);

        let mode = match format {
            RecordingFormat::Text => WriterMode::Text {
                decoder: session_encoding.new_decoder_without_bom_handling(),
                sanitizer: TextSanitizer::default(),
            },
            RecordingFormat::Raw => WriterMode::Raw {
                encoding: session_encoding,
            },
        };

        let (tx, rx) = mpsc::channel();
        let writer = Writer {
            rx,
            out: BufWriter::with_capacity(64 * 1024, file),
            path,
            mode,
        };
        std::thread::Builder::new()
            .name(format!("edgeterm-record-{id}"))
            .spawn(move || writer.run(&header))
            .map_err(|e| AppError::new(format!("cannot start the recording thread: {e}")))?;
        Ok(Recorder { tx })
    }

    /// Queues output for the file. Never blocks; after a write failure the
    /// thread is gone and the bytes are dropped.
    pub fn write(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            let _ = self.tx.send(bytes.to_vec());
        }
    }
}

/// Em-dash `—` when the target file's encoding represents it, ASCII `--`
/// otherwise so single-byte encodings like ISO-8859-2 do not print `?`.
fn banner_dash(format: RecordingFormat, session_encoding: &'static Encoding) -> &'static str {
    match format {
        RecordingFormat::Text => "—",
        RecordingFormat::Raw if session_encoding == UTF_8 => "—",
        RecordingFormat::Raw => {
            if encoding::encode_input(session_encoding, "—") == b"?" {
                "--"
            } else {
                "—"
            }
        }
    }
}

fn encode_banner(
    format: RecordingFormat,
    session_encoding: &'static Encoding,
    text: &str,
) -> Vec<u8> {
    match format {
        RecordingFormat::Text => text.as_bytes().to_vec(),
        RecordingFormat::Raw => encoding::encode_input(session_encoding, text),
    }
}

enum WriterMode {
    Text {
        decoder: Decoder,
        sanitizer: TextSanitizer,
    },
    Raw {
        encoding: &'static Encoding,
    },
}

struct Writer {
    rx: Receiver<Vec<u8>>,
    out: BufWriter<File>,
    path: PathBuf,
    mode: WriterMode,
}

impl Writer {
    fn run(mut self, header: &[u8]) {
        if let Err(e) = self.write_flushed(header) {
            self.report(&e);
            return;
        }
        let mut formatted = String::new();
        while let Ok(mut bytes) = self.rx.recv() {
            // Everything queued behind the chunk goes out in the same batch,
            // and the batch is flushed once the queue is empty, so a burst
            // costs one flush and nothing waits in the buffer afterwards.
            while let Ok(more) = self.rx.try_recv() {
                bytes.extend_from_slice(&more);
            }
            let write_result = match &mut self.mode {
                WriterMode::Raw { .. } => self.write_flushed(&bytes),
                WriterMode::Text { decoder, sanitizer } => {
                    formatted.clear();
                    decode_and_sanitize(decoder, sanitizer, &bytes, false, &mut formatted);
                    if formatted.is_empty() {
                        Ok(())
                    } else {
                        self.write_flushed(formatted.as_bytes())
                    }
                }
            };
            if let Err(e) = write_result {
                self.report(&e);
                return;
            }
        }

        let trailer = match &mut self.mode {
            WriterMode::Raw { encoding } => {
                let text = format!("\r\n==== recording ended {} ====\r\n", stamp(&Local::now()));
                encode_banner(RecordingFormat::Raw, encoding, &text)
            }
            WriterMode::Text { decoder, sanitizer } => {
                formatted.clear();
                decode_and_sanitize(decoder, sanitizer, b"", true, &mut formatted);
                sanitizer.finish(&mut formatted);
                formatted.push_str(&format!(
                    "\r\n==== recording ended {} ====\r\n",
                    stamp(&Local::now())
                ));
                formatted.into_bytes()
            }
        };
        if let Err(e) = self.write_flushed(&trailer) {
            self.report(&e);
        }
    }

    fn write_flushed(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.out.write_all(bytes)?;
        self.out.flush()
    }

    /// Every failure ends the thread, so this runs at most once.
    fn report(&self, error: &std::io::Error) {
        eprintln!(
            "EdgeTerm: recording stopped, cannot write {}: {error}",
            self.path.display()
        );
    }
}

/// Incrementally decodes `bytes` through `decoder` and feeds the resulting
/// Unicode characters through `sanitizer`, appending completed lines to `out`.
fn decode_and_sanitize(
    decoder: &mut Decoder,
    sanitizer: &mut TextSanitizer,
    bytes: &[u8],
    last: bool,
    out: &mut String,
) {
    let mut rest = bytes;
    let mut chunk = String::with_capacity(rest.len().clamp(64, 8192));
    loop {
        chunk.clear();
        let needed = decoder
            .max_utf8_buffer_length(rest.len())
            .unwrap_or(8192)
            .clamp(64, 16 * 1024);
        if chunk.capacity() < needed {
            chunk.reserve(needed - chunk.capacity());
        }
        let (result, read, _) = decoder.decode_to_string(rest, &mut chunk, last);
        rest = &rest[read..];
        if !chunk.is_empty() {
            sanitizer.feed(&chunk, out);
        }
        match result {
            CoderResult::InputEmpty => break,
            CoderResult::OutputFull => continue,
        }
    }
}

// --- streaming VT/ANSI plain-text sanitizer ---------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
enum Cell {
    /// One base character (plus any attached zero-width combining marks).
    Cluster(String),
    /// Trailing column placeholder of an East Asian Wide (2-column) character.
    WideCont,
}

impl Cell {
    fn is_space(&self) -> bool {
        matches!(self, Cell::Cluster(s) if s == " ")
    }
}

#[derive(Debug, Default)]
enum ParseState {
    #[default]
    Normal,
    Esc,
    /// `ESC` followed by intermediate byte(s) `0x20..=0x2f` (e.g. `ESC ( B`).
    EscIntermediate,
    Csi {
        params: String,
        intermediates: String,
    },
    /// `OSC` (`ESC ] ... BEL` or `ESC ] ... ESC \`).
    Osc {
        saw_esc: bool,
        len: usize,
    },
    /// `DCS` / `SOS` / `PM` / `APC` (`ESC P/X/^/_ ... ESC \`).
    ControlString {
        saw_esc: bool,
        len: usize,
    },
}

/// Converts a decoded terminal character stream into readable UTF-8 log lines
/// by stripping VT/ANSI escape sequences and applying in-line cursor / erase
/// edits (`\b`, `\r`, `EL`, `CUB`, `CUF`, `CHA`, `DCH`, `ECH`, `ICH`).
#[derive(Debug, Default)]
struct TextSanitizer {
    state: ParseState,
    line: Vec<Cell>,
    cursor: usize,
    saw_cr_since_newline: bool,
    overwrote_after_cr: bool,
}

impl TextSanitizer {
    fn feed(&mut self, text: &str, out: &mut String) {
        for ch in text.chars() {
            self.step(ch, out);
        }
    }

    /// Flushes any trailing partial line (such as a final shell prompt before
    /// disconnect) without appending an extra newline, since the trailer
    /// begins with `\r\n`.
    fn finish(&mut self, out: &mut String) {
        if !self.line.is_empty() {
            self.render_current_line(out);
            self.reset_line();
        }
    }

    fn step(&mut self, ch: char, out: &mut String) {
        match &mut self.state {
            ParseState::Normal => match ch {
                '\x1b' => self.state = ParseState::Esc,
                '\u{9b}' => {
                    self.state = ParseState::Csi {
                        params: String::new(),
                        intermediates: String::new(),
                    };
                }
                '\u{9d}' => {
                    self.state = ParseState::Osc {
                        saw_esc: false,
                        len: 0,
                    };
                }
                '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => {
                    self.state = ParseState::ControlString {
                        saw_esc: false,
                        len: 0,
                    };
                }
                '\r' => {
                    self.cursor = 0;
                    self.saw_cr_since_newline = true;
                }
                '\n' | '\x0b' | '\x0c' => {
                    self.commit_line(out);
                }
                '\x08' => {
                    let target = self.cursor.saturating_sub(1);
                    self.move_left_to(target);
                }
                '\t' => {
                    self.put_cluster("\t", 1);
                }
                c if c.is_control() => {}
                c => self.put_char(c),
            },
            ParseState::Esc => match ch {
                '[' => {
                    self.state = ParseState::Csi {
                        params: String::new(),
                        intermediates: String::new(),
                    };
                }
                ']' => {
                    self.state = ParseState::Osc {
                        saw_esc: false,
                        len: 0,
                    };
                }
                'P' | 'X' | '^' | '_' => {
                    self.state = ParseState::ControlString {
                        saw_esc: false,
                        len: 0,
                    };
                }
                '\x20'..='\x2f' => {
                    self.state = ParseState::EscIntermediate;
                }
                'E' => {
                    self.state = ParseState::Normal;
                    self.commit_line(out);
                }
                _ => {
                    self.state = ParseState::Normal;
                }
            },
            ParseState::EscIntermediate => match ch {
                '\x20'..='\x2f' => {}
                _ => self.state = ParseState::Normal,
            },
            ParseState::Csi {
                params,
                intermediates,
            } => match ch {
                '\x30'..='\x3f' => {
                    if intermediates.is_empty() && params.len() < 64 {
                        params.push(ch);
                    }
                }
                '\x20'..='\x2f' => {
                    if intermediates.len() < 16 {
                        intermediates.push(ch);
                    }
                }
                '\x40'..='\x7e' => {
                    let p = std::mem::take(params);
                    let inter = std::mem::take(intermediates);
                    self.state = ParseState::Normal;
                    self.apply_csi(&p, &inter, ch, out);
                }
                '\x1b' => self.state = ParseState::Esc,
                '\r' => {
                    self.cursor = 0;
                    self.saw_cr_since_newline = true;
                }
                '\n' => {
                    self.state = ParseState::Normal;
                    self.commit_line(out);
                }
                '\x08' => {
                    let target = self.cursor.saturating_sub(1);
                    self.move_left_to(target);
                }
                _ => {}
            },
            ParseState::Osc { saw_esc, len } => {
                if *saw_esc {
                    if ch == '\\' {
                        self.state = ParseState::Normal;
                    } else {
                        self.state = ParseState::Esc;
                        self.step(ch, out);
                    }
                } else if ch == '\x07' || ch == '\u{9c}' {
                    self.state = ParseState::Normal;
                } else if ch == '\x1b' {
                    *saw_esc = true;
                } else {
                    *len += 1;
                    if *len >= MAX_CONTROL_STRING_CHARS {
                        self.state = ParseState::Normal;
                    }
                }
            }
            ParseState::ControlString { saw_esc, len } => {
                if *saw_esc {
                    if ch == '\\' {
                        self.state = ParseState::Normal;
                    } else {
                        self.state = ParseState::Esc;
                        self.step(ch, out);
                    }
                } else if ch == '\x07' || ch == '\u{9c}' {
                    self.state = ParseState::Normal;
                } else if ch == '\x1b' {
                    *saw_esc = true;
                } else {
                    *len += 1;
                    if *len >= MAX_CONTROL_STRING_CHARS {
                        self.state = ParseState::Normal;
                    }
                }
            }
        }
    }

    fn apply_csi(&mut self, params: &str, intermediates: &str, final_char: char, out: &mut String) {
        let is_private = params
            .bytes()
            .next()
            .is_some_and(|b| matches!(b, b'?' | b'>' | b'<' | b'='));
        if is_private || !intermediates.is_empty() {
            return;
        }

        match final_char {
            // CUF: Cursor Forward
            'C' => {
                let n = csi_param(params, 0, 1).max(1);
                self.cursor = self.cursor.saturating_add(n);
            }
            // CUB: Cursor Backward
            'D' => {
                let n = csi_param(params, 0, 1).max(1);
                self.move_left_to(self.cursor.saturating_sub(n));
            }
            // CHA / HPA: Cursor Horizontal Absolute (1-based)
            'G' | '`' => {
                let col = csi_param(params, 0, 1).saturating_sub(1);
                if col <= self.cursor {
                    self.move_left_to(col);
                } else {
                    self.cursor = col;
                }
            }
            // EL: Erase in Line
            'K' => match csi_param(params, 0, 0) {
                0 => {
                    if self.cursor < self.line.len() {
                        self.unsplit_wide(self.cursor);
                        self.line.truncate(self.cursor);
                        while self.line.last().is_some_and(Cell::is_space)
                            && self.line.len() > self.cursor
                        {
                            self.line.pop();
                        }
                    }
                }
                1 => {
                    let end = (self.cursor + 1).min(self.line.len());
                    if end < self.line.len() {
                        self.unsplit_wide(end);
                    }
                    for cell in &mut self.line[..end] {
                        *cell = Cell::Cluster(" ".into());
                    }
                }
                2 => {
                    self.line.clear();
                }
                _ => {}
            },
            // DCH: Delete Character(s)
            'P' => {
                let n = csi_param(params, 0, 1).max(1);
                if self.cursor < self.line.len() {
                    self.unsplit_wide(self.cursor);
                    let end = self.cursor.saturating_add(n).min(self.line.len());
                    if end < self.line.len() {
                        self.unsplit_wide(end);
                    }
                    self.line.drain(self.cursor..end);
                }
            }
            // ECH: Erase Character(s)
            'X' => {
                let n = csi_param(params, 0, 1).max(1);
                if self.cursor < self.line.len() {
                    self.unsplit_wide(self.cursor);
                    let end = self.cursor.saturating_add(n).min(self.line.len());
                    if end < self.line.len() {
                        self.unsplit_wide(end);
                    }
                    for cell in &mut self.line[self.cursor..end] {
                        *cell = Cell::Cluster(" ".into());
                    }
                    while self.line.len() > self.cursor
                        && self.line.last().is_some_and(Cell::is_space)
                    {
                        self.line.pop();
                    }
                }
            }
            // ICH: Insert Blank Character(s)
            '@' => {
                let n = csi_param(params, 0, 1).max(1).min(1024);
                if self.cursor < self.line.len() {
                    self.unsplit_wide(self.cursor);
                    self.line.splice(
                        self.cursor..self.cursor,
                        std::iter::repeat_n(Cell::Cluster(" ".into()), n),
                    );
                }
            }
            // Vertical motion / absolute screen positioning / full clear:
            // flush any non-empty active line so screen redraws stay on
            // separate lines rather than concatenating onto one line.
            'A' | 'B' | 'E' | 'F' | 'H' | 'f' => {
                if !self.line.is_empty() {
                    self.commit_line(out);
                } else {
                    self.cursor = 0;
                }
            }
            'J' => {
                let mode = csi_param(params, 0, 0);
                if (mode == 2 || mode == 3) && !self.line.is_empty() {
                    self.commit_line(out);
                }
            }
            _ => {}
        }
    }

    fn move_left_to(&mut self, target: usize) {
        self.cursor = target;
        while self.line.len() > self.cursor && self.line.last().is_some_and(Cell::is_space) {
            self.line.pop();
        }
    }

    fn put_char(&mut self, ch: char) {
        let width = char_display_width(ch);
        if width == 0 {
            if self.cursor > 0 && self.cursor <= self.line.len() {
                let mut idx = self.cursor - 1;
                if matches!(self.line.get(idx), Some(Cell::WideCont)) && idx > 0 {
                    idx -= 1;
                }
                if let Some(Cell::Cluster(s)) = self.line.get_mut(idx) {
                    s.push(ch);
                }
            }
            return;
        }
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        self.put_cluster(s, width);
    }

    fn put_cluster(&mut self, cluster: &str, width: usize) {
        if self.saw_cr_since_newline {
            self.overwrote_after_cr = true;
        }
        while self.line.len() < self.cursor {
            self.line.push(Cell::Cluster(" ".into()));
        }

        if self.cursor < self.line.len() {
            self.unsplit_wide(self.cursor);
        }
        if width == 2 && self.cursor + 1 < self.line.len() {
            self.unsplit_wide(self.cursor + 1);
        }

        let cell = Cell::Cluster(cluster.to_string());
        if self.cursor == self.line.len() {
            self.line.push(cell);
        } else {
            self.line[self.cursor] = cell;
            // Overwriting the left half of a wide char with a narrow char
            // leaves an orphaned `WideCont` in `cursor + 1`; turn it into a space.
            if width == 1 && matches!(self.line.get(self.cursor + 1), Some(Cell::WideCont)) {
                self.line[self.cursor + 1] = Cell::Cluster(" ".into());
            }
        }

        if width == 2 {
            if self.cursor + 1 == self.line.len() {
                self.line.push(Cell::WideCont);
            } else {
                if matches!(self.line.get(self.cursor + 2), Some(Cell::WideCont)) {
                    self.line[self.cursor + 2] = Cell::Cluster(" ".into());
                }
                self.line[self.cursor + 1] = Cell::WideCont;
            }
        }

        self.cursor += width;
    }

    /// If `col` points to the trailing half (`WideCont`) of a 2-column glyph,
    /// replaces both halves with single-column spaces before an edit splits it.
    fn unsplit_wide(&mut self, col: usize) {
        if matches!(self.line.get(col), Some(Cell::WideCont)) {
            self.line[col] = Cell::Cluster(" ".into());
            if col > 0 {
                self.line[col - 1] = Cell::Cluster(" ".into());
            }
        }
    }

    fn commit_line(&mut self, out: &mut String) {
        self.render_current_line(out);
        out.push_str("\r\n");
        self.reset_line();
    }

    fn render_current_line(&mut self, out: &mut String) {
        if self.overwrote_after_cr {
            while self.line.last().is_some_and(Cell::is_space) {
                self.line.pop();
            }
        }
        for cell in &self.line {
            if let Cell::Cluster(s) = cell {
                out.push_str(s);
            }
        }
    }

    fn reset_line(&mut self) {
        self.line.clear();
        self.cursor = 0;
        self.saw_cr_since_newline = false;
        self.overwrote_after_cr = false;
    }
}

fn csi_param(params: &str, index: usize, default: usize) -> usize {
    params
        .split(';')
        .nth(index)
        .and_then(|part| part.split(':').next())
        .filter(|part| !part.is_empty())
        .and_then(|part| part.parse::<usize>().ok())
        .map(|val| {
            if val == 0 && default != 0 {
                default
            } else {
                val
            }
        })
        .unwrap_or(default)
}

/// Terminal column width (0 for combining marks, 2 for East Asian Wide /
/// Fullwidth CJK and emoji, 1 otherwise) so wide-character backspaces such as
/// `\b\b  \b\b` align accurately with the glyph they erase.
fn char_display_width(ch: char) -> usize {
    let u = ch as u32;
    if matches!(
        u,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xFEFF
            | 0xE0100..=0xE01EF
    ) {
        return 0;
    }
    if matches!(
        u,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0x33BF
            | 0x33FF..=0xA4CF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1F64F
            | 0x1F680..=0x1F6FF
            | 0x1F900..=0x1F9FF
            | 0x1FA70..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

fn stamp(time: &DateTime<Local>) -> String {
    time.format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Creates `<stem>_<YYYYMMDD>_<HHMMSS>.log` in `dir`, exclusively so two
/// sessions of one profile opened in the same second get separate files
/// (`…_2.log`, `…_3.log`) rather than interleaving in one.
fn create_file(dir: &Path, stem: &str, time: &DateTime<Local>) -> Result<(PathBuf, File)> {
    let base = format!("{stem}_{}", time.format("%Y%m%d_%H%M%S"));
    for attempt in 1..=MAX_SAME_SECOND {
        let name = if attempt == 1 {
            format!("{base}.{EXTENSION}")
        } else {
            format!("{base}_{attempt}.{EXTENSION}")
        };
        let path = dir.join(name);
        match File::options().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(AppError::new(format!(
                    "cannot create the recording {}: {e}",
                    path.display()
                )))
            }
        }
    }
    Err(AppError::new(format!(
        "cannot create a recording in {}: too many files of the same second",
        dir.display()
    )))
}

/// The profile name as the start of a file name: characters no file system
/// or shell is happy with become `_`, surrounding whitespace and dots go
/// (a leading dot hides the file, a trailing one is dropped on Windows),
/// and an empty result is called `session`.
pub(crate) fn file_stem(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let stem: String = cleaned
        .trim_matches(|c: char| c.is_whitespace() || c == '.')
        .chars()
        .take(MAX_STEM_CHARS)
        .collect();
    let stem = stem.trim_end_matches(|c: char| c.is_whitespace() || c == '.');
    if stem.is_empty() {
        "session".to_string()
    } else {
        stem.to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::model::SessionKind;

    fn scratch_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("edgeterm-rec-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The file once the writer thread has closed it: the trailer is the
    /// last thing written, so its presence means everything before it is
    /// on disk too.
    fn wait_for_trailer(path: &Path) -> Vec<u8> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let contents = fs::read(path).unwrap_or_default();
            if contents.ends_with(b"====\r\n")
                && contents.windows(15).any(|w| w == b"recording ended")
            {
                return contents;
            }
            assert!(Instant::now() < deadline, "the recording was never closed");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn single_recording_path(dir: &Path) -> PathBuf {
        let files: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1, "{files:?}");
        files[0].clone()
    }

    #[test]
    fn default_recording_transcodes_encoding_and_strips_escape_sequences() {
        let dir = scratch_dir();
        let mut profile = crate::tests::profile(SessionKind::Ssh);
        profile.name = "华为交换机".into();
        profile.host = Some("10.131.1.253".into());
        profile.encoding = Some("gbk".into());
        profile.record = true;
        profile.record_dir = Some(dir.display().to_string());

        let recorder = Recorder::start("s-text", &profile).expect("start recording");
        let path = single_recording_path(&dir);
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("华为交换机_"), "{name}");
        assert!(name.ends_with(".log"), "{name}");

        // OSC window title + bracketed paste + ANSI colour + GBK Chinese text
        // ("状态正常") split across chunk boundaries Mid-GBK-Character!
        let gbk_status = encoding::encode_input(encoding_rs::GBK, "状态正常");
        assert_eq!(gbk_status.len(), 8);
        recorder.write(b"\x1b]0;ops@S5735:~\x07\x1b[?2004h\x1b[1;32m<S5735>\x1b[0m ");
        recorder.write(&gbk_status[..3]); // splits second GBK character across chunks
        recorder.write(&gbk_status[3..]);
        recorder.write(b"\r\n");

        // Huawei VRP "-- More --" pager prompt erased via CUB + spaces + CUB,
        // followed by actual interface line and a backspace-edited command.
        recorder.write(b"  ---- More ----\x1b[16D                \x1b[16DInterface GE0/0/1\r\n");
        let gbk_typo = encoding::encode_input(encoding_rs::GBK, "dis 你好");
        recorder.write(&gbk_typo);
        recorder.write(b"\x08\x08  \x08\x08");
        recorder.write(&encoding::encode_input(encoding_rs::GBK, "们\r\n"));
        // Progress overwrite with CR and trailing partial prompt before close.
        recorder.write(b"Downloading 10%\rDownloading 100%\r\x1b[KDone\r\n<S5735>");
        drop(recorder);

        let contents = wait_for_trailer(&path);
        let text = std::str::from_utf8(&contents).expect("text recording must be valid UTF-8");
        assert!(
            text.starts_with(
                "==== EdgeTerm: 华为交换机 (ssh 10.131.1.253:22) — recording started "
            ),
            "header: {text}"
        );
        let body_start = text.find("====\r\n").unwrap() + "====\r\n".len();
        let body_end = text.rfind("\r\n==== recording ended ").unwrap();
        assert_eq!(
            &text[body_start..body_end],
            "<S5735> 状态正常\r\nInterface GE0/0/1\r\ndis 你们\r\nDone\r\n<S5735>"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn records_the_raw_output_between_header_and_trailer() {
        let dir = scratch_dir();
        let mut profile = crate::tests::profile(SessionKind::Local);
        profile.name = "rec: test".into();
        profile.record = true;
        profile.record_dir = Some(dir.display().to_string());
        profile.record_format = Some(RecordingFormat::Raw);

        let recorder = Recorder::start("s1", &profile).expect("start recording");
        let path = single_recording_path(&dir);
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("rec_ test_"), "{name}");
        assert!(name.ends_with(".log"), "{name}");

        recorder.write(b"hello ");
        recorder.write(b"");
        recorder.write(b"\x1b[31mworld\x1b[0m\r\n");
        drop(recorder);

        let contents = wait_for_trailer(&path);
        let text = String::from_utf8_lossy(&contents);
        assert!(
            text.starts_with("==== EdgeTerm: rec: test (shell "),
            "header: {text}"
        );
        assert!(text.contains("recording started"), "{text}");
        let body_start = text.find("====\r\n").unwrap() + "====\r\n".len();
        assert!(
            text[body_start..]
                .starts_with("hello \x1b[31mworld\x1b[0m\r\n\r\n==== recording ended "),
            "body: {:?}",
            &text[body_start..]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn raw_recording_in_legacy_encoding_encodes_header_consistently() {
        let dir = scratch_dir();
        let mut profile = crate::tests::profile(SessionKind::Serial);
        profile.name = "串口日志".into();
        profile.encoding = Some("gbk".into());
        profile.record = true;
        profile.record_dir = Some(dir.display().to_string());
        profile.record_format = Some(RecordingFormat::Raw);

        let recorder = Recorder::start("s-raw-gbk", &profile).expect("start recording");
        let path = single_recording_path(&dir);
        recorder.write(&encoding::encode_input(
            encoding_rs::GBK,
            "\x1b[33m警告\x1b[0m\r\n",
        ));
        drop(recorder);

        let contents = wait_for_trailer(&path);
        let (decoded, _, had_errors) = encoding_rs::GBK.decode(&contents);
        assert!(
            !had_errors,
            "entire GBK raw log (including header/trailer) must decode cleanly as GBK"
        );
        assert!(decoded.contains("EdgeTerm: 串口日志"));
        assert!(decoded.contains("\x1b[33m警告\x1b[0m\r\n"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sanitizer_preserves_intentional_trailing_spaces_and_handles_osc_st_and_dcs() {
        let mut s = TextSanitizer::default();
        let mut out = String::new();
        s.feed(
            "\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\   \r\n\x1bP1$r0 q\x1b\\ok\n",
            &mut out,
        );
        assert_eq!(out, "link   \r\nok\r\n");
    }

    #[test]
    fn an_empty_folder_field_means_the_default_and_a_bad_one_is_an_error() {
        let mut profile = crate::tests::profile(SessionKind::Serial);
        profile.record = true;
        // A file where the folder should be: create_dir_all fails on it.
        let dir = scratch_dir();
        let blocker = dir.join("not-a-folder");
        fs::write(&blocker, b"x").unwrap();
        profile.record_dir = Some(blocker.display().to_string());
        let error = Recorder::start("s2", &profile)
            .err()
            .expect("a file in the folder's place must fail");
        assert!(error.0.contains("recording folder"), "{error}");
        fs::remove_dir_all(&dir).unwrap();

        // Blank means the default folder; only the choice of path is checked
        // here, since the default lives in the user's Documents.
        profile.record_dir = Some("   ".into());
        let dir = profile
            .record_dir
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_dir);
        assert_eq!(dir, default_dir());
        assert!(
            default_dir().ends_with("EdgeTerm Recordings") || default_dir().ends_with("recordings")
        );
    }

    #[test]
    fn file_stem_is_safe_on_every_platform() {
        assert_eq!(file_stem("prod db"), "prod db");
        assert_eq!(file_stem("user@host:22/tty"), "user@host_22_tty");
        assert_eq!(file_stem(" .hidden. "), "hidden");
        assert_eq!(file_stem("a\u{7}b\"c<d>e|f*g?h\\i"), "a_b_c_d_e_f_g_h_i");
        assert_eq!(file_stem(""), "session");
        assert_eq!(file_stem("..."), "session");
        assert_eq!(file_stem("中文 会话"), "中文 会话");
        let long = "x".repeat(200);
        assert_eq!(file_stem(&long).chars().count(), MAX_STEM_CHARS);
    }

    #[test]
    fn same_second_recordings_get_separate_files() {
        let dir = scratch_dir();
        let now = Local::now();
        let (first, _) = create_file(&dir, "s", &now).unwrap();
        let (second, _) = create_file(&dir, "s", &now).unwrap();
        let (third, _) = create_file(&dir, "s", &now).unwrap();
        let base = format!("s_{}", now.format("%Y%m%d_%H%M%S"));
        assert_eq!(
            first.file_name().unwrap().to_str().unwrap(),
            format!("{base}.log")
        );
        assert_eq!(
            second.file_name().unwrap().to_str().unwrap(),
            format!("{base}_2.log")
        );
        assert_eq!(
            third.file_name().unwrap().to_str().unwrap(),
            format!("{base}_3.log")
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
