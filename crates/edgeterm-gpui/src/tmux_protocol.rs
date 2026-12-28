//! tmux `-CC` byte framing, pane title rewriting and layout parsing.
//!
//! Ported from `src/tmuxProtocol.ts`. The control-mode protocol lives inside
//! a DCS 1000p string, so read boundaries carry no meaning and a partial
//! start marker or line has to survive across feeds.

const START: &[u8] = b"\x1bP1000p";
const MAX_LINE: usize = 8 * 1024 * 1024;

pub trait TmuxStreamEvents {
    fn data(&mut self, bytes: &[u8]);
    fn start(&mut self);
    fn line(&mut self, bytes: &[u8]);
    fn end(&mut self);
    fn error(&mut self, message: &str);
}

/// Keeps only an incomplete prefix/line; ordinary bytes pass through.
#[derive(Default)]
pub struct TmuxStream {
    prefix: Vec<u8>,
    line: Vec<u8>,
    escape: bool,
    dropping: bool,
    pub active: bool,
}

impl TmuxStream {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, bytes: &[u8], events: &mut dyn TmuxStreamEvents) {
        if !self.active && self.prefix.is_empty() && !bytes.contains(&27) {
            events.data(bytes);
            return;
        }
        let mut ordinary: Vec<u8> = Vec::new();
        for &byte in bytes {
            if !self.active {
                if byte == START[self.prefix.len()] {
                    self.prefix.push(byte);
                    if self.prefix.len() == START.len() {
                        if !ordinary.is_empty() {
                            events.data(&ordinary);
                            ordinary.clear();
                        }
                        self.prefix.clear();
                        self.active = true;
                        events.start();
                    }
                } else {
                    ordinary.extend_from_slice(&self.prefix);
                    self.prefix.clear();
                    if byte == START[0] {
                        self.prefix.push(byte);
                    } else {
                        ordinary.push(byte);
                    }
                }
                continue;
            }
            if self.escape && byte == 0x5c {
                self.active = false;
                self.escape = false;
                self.line.clear();
                self.dropping = false;
                events.end();
                continue;
            }
            if self.escape {
                self.line.push(0x1b);
            }
            self.escape = byte == 0x1b;
            if self.escape {
                continue;
            }
            if byte == b'\n' {
                if !self.dropping {
                    if self.line.last() == Some(&b'\r') {
                        self.line.pop();
                    }
                    let line = std::mem::take(&mut self.line);
                    events.line(&line);
                }
                self.line.clear();
                self.dropping = false;
            } else if !self.dropping {
                self.line.push(byte);
                if self.line.len() > MAX_LINE {
                    self.line.clear();
                    self.dropping = true;
                    events.error("tmux sent an oversized protocol line.");
                }
            }
        }
        if !ordinary.is_empty() {
            events.data(&ordinary);
        }
    }

    pub fn reset(&mut self) {
        self.prefix.clear();
        self.line.clear();
        self.escape = false;
        self.dropping = false;
        self.active = false;
    }
}

/// Programs see TERM=screen/tmux. Its ESC k title string is not xterm syntax.
#[derive(Default)]
pub struct TmuxPaneStream {
    escape: bool,
}

impl TmuxPaneStream {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        if !self.escape && !bytes.contains(&27) {
            return bytes.to_vec();
        }
        let mut output = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            if self.escape {
                self.escape = false;
                if byte == 0x6b {
                    output.extend_from_slice(&[27, 93, 50, 59]);
                    continue;
                }
                output.push(27);
            }
            if byte == 27 {
                self.escape = true;
            } else {
                output.push(byte);
            }
        }
        output
    }
}

/// Unescape octal bytes without decoding the pane's character encoding.
pub fn tmux_bytes(input: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(input.len());
    let mut index = 0usize;
    while index < input.len() {
        if input[index] == b'\\'
            && index + 3 < input.len()
            && (48..=51).contains(&input[index + 1])
            && (48..=55).contains(&input[index + 2])
            && (48..=55).contains(&input[index + 3])
        {
            result.push(
                (input[index + 1] - 48) * 64
                    + (input[index + 2] - 48) * 8
                    + (input[index + 3] - 48),
            );
            index += 4;
        } else {
            result.push(input[index]);
            index += 1;
        }
    }
    result
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TmuxLayout {
    pub cols: u32,
    pub rows: u32,
    pub x: u32,
    pub y: u32,
    pub pane: Option<String>,
    pub direction: Option<TmuxDirection>,
    pub children: Vec<TmuxLayout>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TmuxDirection {
    Row,
    Column,
}

/// tmux's cell geometry includes a one-cell separator between siblings.
pub fn parse_tmux_layout(value: &str) -> Result<TmuxLayout, String> {
    let bytes = value.as_bytes();
    let mut offset = value
        .find(',')
        .ok_or_else(|| "Invalid tmux layout".to_string())?
        + 1;
    let mut count = 0usize;
    let root = parse_layout_node(bytes, &mut offset, 0, &mut count)?;
    if offset != bytes.len() {
        return Err("Trailing tmux layout data".into());
    }
    Ok(root)
}

fn parse_number(bytes: &[u8], offset: &mut usize) -> Result<u32, String> {
    let start = *offset;
    while *offset < bytes.len() && bytes[*offset].is_ascii_digit() {
        *offset += 1;
    }
    if *offset == start {
        return Err("Invalid tmux layout".into());
    }
    let text = std::str::from_utf8(&bytes[start..*offset]).map_err(|_| "Invalid tmux layout")?;
    text.parse::<u32>()
        .map_err(|_| "Invalid tmux layout".into())
}

fn parse_layout_node(
    bytes: &[u8],
    offset: &mut usize,
    depth: usize,
    count: &mut usize,
) -> Result<TmuxLayout, String> {
    if depth > 64 || {
        *count += 1;
        *count > 1024
    } {
        return Err("tmux layout is too large".into());
    }
    let cols = parse_number(bytes, offset)?;
    if bytes.get(*offset) != Some(&b'x') {
        return Err("Invalid tmux layout".into());
    }
    *offset += 1;
    let rows = parse_number(bytes, offset)?;
    if bytes.get(*offset) != Some(&b',') {
        return Err("Invalid tmux layout".into());
    }
    *offset += 1;
    let x = parse_number(bytes, offset)?;
    if bytes.get(*offset) != Some(&b',') {
        return Err("Invalid tmux layout".into());
    }
    *offset += 1;
    let y = parse_number(bytes, offset)?;
    if cols < 1 || rows < 1 || [cols, rows, x, y].iter().any(|n| *n > 100_000) {
        return Err("Invalid tmux pane dimensions".into());
    }
    let mut node = TmuxLayout {
        cols,
        rows,
        x,
        y,
        pane: None,
        direction: None,
        children: Vec::new(),
    };
    if bytes.get(*offset) == Some(&b',') {
        *offset += 1;
        let start = *offset;
        while *offset < bytes.len() && bytes[*offset].is_ascii_digit() {
            *offset += 1;
        }
        if *offset == start {
            return Err("Invalid tmux pane ID".into());
        }
        node.pane = Some(format!(
            "%{}",
            std::str::from_utf8(&bytes[start..*offset]).unwrap_or("")
        ));
    } else {
        let open = bytes.get(*offset).copied();
        *offset += 1;
        let (direction, close) = match open {
            Some(b'{') => (TmuxDirection::Row, b'}'),
            Some(b'[') => (TmuxDirection::Column, b']'),
            _ => return Err("Invalid tmux split".into()),
        };
        node.direction = Some(direction);
        loop {
            node.children
                .push(parse_layout_node(bytes, offset, depth + 1, count)?);
            if bytes.get(*offset) != Some(&b',') {
                break;
            }
            *offset += 1;
        }
        if bytes.get(*offset) != Some(&close) || node.children.len() < 2 {
            return Err("Invalid tmux split boundary".into());
        }
        *offset += 1;
    }
    Ok(node)
}

pub fn tmux_leaves(node: &TmuxLayout) -> Vec<&TmuxLayout> {
    if node.pane.is_some() {
        return vec![node];
    }
    node.children.iter().flat_map(tmux_leaves).collect()
}

pub fn tmux_id(id: &str, kind: char) -> Result<String, String> {
    let Some(rest) = id.strip_prefix(kind) else {
        return Err("Invalid tmux ID".into());
    };
    if rest.is_empty() || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("Invalid tmux ID".into());
    }
    Ok(id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Recorder {
        ordinary: Vec<u8>,
        lines: Vec<Vec<u8>>,
        starts: usize,
        ends: usize,
        errors: usize,
    }

    impl Recorder {
        fn new() -> Self {
            Self {
                ordinary: Vec::new(),
                lines: Vec::new(),
                starts: 0,
                ends: 0,
                errors: 0,
            }
        }
    }

    impl TmuxStreamEvents for Recorder {
        fn data(&mut self, bytes: &[u8]) {
            self.ordinary.extend_from_slice(bytes);
        }
        fn start(&mut self) {
            self.starts += 1;
        }
        fn line(&mut self, bytes: &[u8]) {
            self.lines.push(bytes.to_vec());
        }
        fn end(&mut self) {
            self.ends += 1;
        }
        fn error(&mut self, _message: &str) {
            self.errors += 1;
        }
    }

    #[test]
    fn rewrites_screen_titles_across_boundaries() {
        let mut stream = TmuxPaneStream::new();
        let mut output = Vec::new();
        let input = "\x1bkprintf\x1b\\你好\r\n\x1b[32mgreen".as_bytes();
        for byte in input {
            output.extend_from_slice(&stream.feed(std::slice::from_ref(byte)));
        }
        assert_eq!(
            String::from_utf8_lossy(&output),
            "\x1b]2;printf\x1b\\你好\r\n\x1b[32mgreen"
        );
    }

    #[test]
    fn detects_entry_lines_and_exit_at_every_cut() {
        let wire = b"before\x1bP1000p%begin 1 2 0\r\n%end 1 2 0\r\n%output %0 hello\\015\\012\r\n%exit\r\n\x1b\\after";
        for cut in 0..=wire.len() {
            let mut stream = TmuxStream::new();
            let mut recorder = Recorder::new();
            stream.feed(&wire[..cut], &mut recorder);
            stream.feed(&wire[cut..], &mut recorder);
            assert_eq!(String::from_utf8_lossy(&recorder.ordinary), "beforeafter");
            let lines: Vec<String> = recorder
                .lines
                .iter()
                .map(|line| String::from_utf8_lossy(line).into_owned())
                .collect();
            assert_eq!(
                lines,
                vec![
                    "%begin 1 2 0",
                    "%end 1 2 0",
                    "%output %0 hello\\015\\012",
                    "%exit"
                ]
            );
            assert_eq!(recorder.starts, 1);
            assert_eq!(recorder.ends, 1);
            assert!(!stream.active);
        }
    }

    #[test]
    fn passes_ansi_and_lookalikes_through_byte_for_byte() {
        let wire = b"\x1b[31mred\x1b[0m\x1bP1001pvalue\x1b\\\x1b\x1b[H";
        let mut stream = TmuxStream::new();
        let mut recorder = Recorder::new();
        for byte in wire {
            stream.feed(&[*byte], &mut recorder);
        }
        assert_eq!(recorder.ordinary, wire);
        assert_eq!(recorder.starts, 0);
    }

    #[test]
    fn unescapes_octal_without_double_interpreting() {
        let mut input = vec![255];
        input.extend_from_slice(b"\\000\\033\\134015");
        input.push(195);
        assert_eq!(tmux_bytes(&input), vec![255, 0, 27, 92, 48, 49, 53, 195]);
    }

    #[test]
    fn parses_nested_layouts_and_leaves() {
        let layout = parse_tmux_layout(
            "abcd,120x40,0,0{59x40,0,0,2,60x40,60,0[60x19,60,0,5,60x20,60,20,9]}",
        )
        .unwrap();
        assert_eq!(layout.direction, Some(TmuxDirection::Row));
        assert_eq!(layout.children[1].direction, Some(TmuxDirection::Column));
        let leaves: Vec<(Option<String>, u32, u32, u32, u32)> = tmux_leaves(&layout)
            .into_iter()
            .map(|leaf| (leaf.pane.clone(), leaf.x, leaf.y, leaf.cols, leaf.rows))
            .collect();
        assert_eq!(
            leaves,
            vec![
                (Some("%2".into()), 0, 0, 59, 40),
                (Some("%5".into()), 60, 0, 60, 19),
                (Some("%9".into()), 60, 20, 60, 20),
            ]
        );
    }

    #[test]
    fn rejects_malformed_layouts() {
        for value in [
            "",
            "abcd,0x4,0,0,1",
            "abcd,80x24,0,0{40x24,0,0,1}",
            "abcd,80x24,0,0,1;kill-server",
        ] {
            assert!(parse_tmux_layout(value).is_err(), "{value:?}");
        }
    }
}
