//! OSC 52 program clipboard writes (issue #65).
//!
//! tmux, vim, Neovim and TUI agents copy with OSC 52, the only way a program
//! on the far end of a session can reach the local clipboard. The payload is
//! decoded here; whether it is written, confirmed or dropped is decided by the
//! caller from the `program_clipboard` setting.

use base64::Engine;

/// The text an OSC 52 payload (`Pc;Pd`) asks to put on the clipboard, or `None`
/// when there is nothing to write.
///
/// `Pd` is base64. A `?` asks the terminal to send the clipboard back, which
/// is never answered: anything on the far end of an SSH session could read
/// whatever the user last copied. An empty `Pd` asks to clear the clipboard,
/// which is not worth a prompt either. `Pc` names the selections: empty means
/// the default (`s 0`), and `c`, `s` and the cut buffers `0`–`7` all land on
/// the one clipboard there is; a request for only the primary selection or
/// the secondary one (`p`, `q`) is left alone, since the clipboard is not
/// what the program asked for.
pub fn parse_osc52(data: &str) -> Option<String> {
    let split = data.find(';')?;
    let targets = &data[..split];
    let payload: String = data[split + 1..]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if !targets.is_empty() && !targets.chars().any(|c| matches!(c, 'c' | 's' | '0'..='7')) {
        return None;
    }
    if payload.is_empty() || payload == "?" || !valid_base64(&payload) {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.as_bytes())
        .ok()?;
    let text = String::from_utf8_lossy(&bytes);
    if text.is_empty() {
        None
    } else {
        Some(text.into_owned())
    }
}

fn valid_base64(payload: &str) -> bool {
    let bytes = payload.as_bytes();
    let mut padding = 0;
    for &b in bytes {
        if b == b'=' {
            padding += 1;
        } else if b.is_ascii_alphanumeric() || b == b'+' || b == b'/' {
            if padding > 0 {
                return false;
            }
        } else {
            return false;
        }
    }
    padding <= 2
}

/// Extracts OSC 52 payloads from a session's output stream.
///
/// Sequences can be split across output chunks, so the scanner keeps the
/// unfinished tail between calls and only reports payloads whose terminator
/// (`BEL` or `ST`) has arrived. The bytes themselves are still passed to the
/// terminal parser unchanged; `vt100` ignores OSC commands it does not know.
#[derive(Default)]
pub struct Osc52Scanner {
    pending: Vec<u8>,
}

const OSC52_PREFIX: &[u8] = b"\x1b]52;";
/// A runaway unterminated sequence is dropped rather than buffered forever.
const MAX_PENDING: usize = 1 << 20;

impl Osc52Scanner {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        self.pending.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            let Some(start) = find_prefix(&self.pending) else {
                // Keep a short tail: the prefix itself may be split across
                // chunks.
                let keep = (OSC52_PREFIX.len() - 1).min(self.pending.len());
                let drain_to = self.pending.len() - keep;
                self.pending.drain(..drain_to);
                break;
            };
            let data_start = start + OSC52_PREFIX.len();
            let Some((end, next)) = find_terminator(&self.pending, data_start) else {
                if start > 0 {
                    self.pending.drain(..start);
                }
                if self.pending.len() > MAX_PENDING {
                    self.pending.clear();
                }
                break;
            };
            let data = String::from_utf8_lossy(&self.pending[data_start..end]).into_owned();
            if let Some(text) = parse_osc52(&data) {
                out.push(text);
            }
            self.pending.drain(..next);
        }
        out
    }
}

fn find_prefix(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(OSC52_PREFIX.len())
        .position(|window| window == OSC52_PREFIX)
}

/// Finds the end of an OSC string starting at `from`: BEL or `ESC \`.
/// Returns `(data_end, index_after_terminator)`.
fn find_terminator(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == 0x07 {
            return Some((i, i + 1));
        }
        if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'\\') {
            return Some((i, i + 2));
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base64_of(text: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
    }

    #[test]
    fn decodes_the_text_a_program_copies_utf8_included() {
        assert_eq!(
            parse_osc52(&format!("c;{}", base64_of("hello"))).as_deref(),
            Some("hello")
        );
        assert_eq!(
            parse_osc52(&format!(";{}", base64_of("你好 🙂"))).as_deref(),
            Some("你好 🙂")
        );
        assert_eq!(
            parse_osc52(&format!("s0;{}", base64_of("x"))).as_deref(),
            Some("x")
        );
    }

    #[test]
    fn never_answers_a_read_and_ignores_clears_and_garbage() {
        assert_eq!(parse_osc52("c;?"), None);
        assert_eq!(parse_osc52("c;"), None);
        assert_eq!(parse_osc52("c;not base64!"), None);
        assert_eq!(parse_osc52(&base64_of("no selection field")), None);
    }

    #[test]
    fn leaves_requests_for_only_the_primary_selection_alone() {
        assert_eq!(parse_osc52(&format!("p;{}", base64_of("x"))), None);
        assert_eq!(
            parse_osc52(&format!("pc;{}", base64_of("x"))).as_deref(),
            Some("x")
        );
    }

    #[test]
    fn scanner_reports_payloads_split_across_chunks() {
        let mut scanner = Osc52Scanner::default();
        let sequence = format!("\x1b]52;c;{}\x07", base64_of("split"));
        let (head, tail) = sequence.split_at(6);
        assert!(scanner.feed(head.as_bytes()).is_empty());
        assert_eq!(scanner.feed(tail.as_bytes()), vec!["split".to_string()]);
    }

    #[test]
    fn scanner_accepts_st_terminator_and_ignores_other_output() {
        let mut scanner = Osc52Scanner::default();
        let sequence = format!(
            "before\x1b]52;c;{}\x1b\\after\x1b]0;title\x07",
            base64_of("st")
        );
        assert_eq!(scanner.feed(sequence.as_bytes()), vec!["st".to_string()]);
        assert!(scanner.feed(b"plain output").is_empty());
    }

    #[test]
    fn terminal_parser_ignores_osc52_bytes() {
        let mut view = crate::terminal::TerminalView::new(20, 2, None, 10);
        view.process(format!("a\x1b]52;c;{}\x07b", base64_of("hidden")).as_bytes());
        let text = view.screen().contents();
        assert!(text.contains("ab"));
        assert!(!text.contains("hidden"));
        assert!(!text.contains("52;"));
    }

    #[test]
    fn scanner_drops_read_requests_and_keeps_later_writes() {
        let mut scanner = Osc52Scanner::default();
        let sequence = format!("\x1b]52;c;?\x07\x1b]52;c;{}\x07", base64_of("second"));
        assert_eq!(
            scanner.feed(sequence.as_bytes()),
            vec!["second".to_string()]
        );
    }
}
