//! WindTerm-style semantic coloring for plain terminal output.
//!
//! Ported from `src/semanticColors.ts`. Ranges are byte offsets into the
//! line's text; the renderer maps them to terminal columns. Results are cached
//! per (theme background, text) because a frame reads the same rows again.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use fancy_regex::{Captures, Regex};
use parking_lot::Mutex;

use crate::serialx::serialx_line;
use crate::theme::ThemeMode;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticRange {
    pub start: usize,
    pub end: usize,
    pub color: u32,
    pub underline: bool,
    pub background: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct SemanticLine {
    pub ranges: Vec<SemanticRange>,
    pub band: Option<u32>,
}

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pat).expect("semantic coloring regex must compile"));
    };
}

re!(PERMISSION_LINE, r"^[bcdlps-][rwxStTs-]{9}[+@.]?(?:\s|$)");
re!(
    POWERSHELL_MODE,
    r"(?:^|\s)(?!-{6})([dl-][a-][r-][h-][s-][l-])(?=\s)"
);
re!(
    POWERSHELL_MODE_LINE,
    r"^(?!-{6})[dl-][a-][r-][h-][s-][l-]\s"
);
re!(
    USER_PROMPT,
    r"^\[?([A-Za-z0-9._-]+)@([A-Za-z0-9._-]+)(?::|\s+)([^\]$#>%❯]*?)\]?\s*([$#>%❯])(?=\s|$)"
);
re!(
    BARE_PROMPT,
    r"^([A-Za-z~/][\w.~/-]*\s?)?(>>>|[$#%>❯➜])(?=\s)"
);
re!(
    WINDOWS_PROMPT,
    r"^(?:(PS)\s?([A-Za-z]:\\[^<>|]*?|[/~][^<>|]*?)?|([A-Za-z]:\\[^<>|]*?))>"
);
re!(HEADER_PUNCT, r#"[:=,"'`]"#);
re!(HEADER_SPACES, r"\s{2,}");
re!(HEADER_LOWER, r"[a-z]");
re!(HEADER_TOKEN, r"^[%A-Z][A-Za-z0-9%/()._+-]*$");
re!(HEADER_SHORT, r"^[a-z][a-z]{0,3}$");
re!(DIFF_HUNK, r"^@@(?:\s|$)");
re!(DIFF_ADD, r"^\+(?!\+\+)");
re!(DIFF_REMOVE, r"^-(?!--)");
re!(YAML_LIST, r"^- \S");
re!(DIFF_HEADER, r"^(?:\+\+\+|---)\s");
re!(COMMENT_LINE, r"^\s*(?:#!|#+(?:\s|$)|//(?:\s|$))");
re!(SECTION_LINE, r"^\s*\[[^\]\s][^\]]*\]\s*$");
re!(
    ERROR_BAND,
    r"(?:^|[\s\[(|])(?:ERROR|FATAL|PANIC|CRIT(?:ICAL)?|EMERG(?:ENCY)?|SEVERE|Traceback)\b|^\s*error(?:\[E\d+\])?:"
);
re!(WARN_BAND, r"(?:^|[\s\[(|])WARN(?:ING)?\b|^\s*warning:");
re!(
    PERMISSION_IN_LINE,
    r"(?:^|\s)([bcdlps-][rwxStTs-]{9}[+@.]?)(?=\s|$)"
);
re!(LS_COLUMNS, r"^\S+\s+\d+\s+([\w.$-]+)\s+([\w.$-]+)\s");
re!(
    BUILD_VERB,
    r"^\s*(Compiling|Checking|Building|Bundling|Downloading|Downloaded|Fetching|Cloning|Resolving|Updating|Installing|Installed|Documenting|Packaging|Uploading|Verifying|Linking|Testing|Running|Generating|Collecting|Preparing|Extracting|Pulling|Pushing|Creating|Removing|Starting|Stopping)\b"
);
re!(
    BUILD_DONE,
    r"^\s*(Finished|Done|Success|Succeeded|Passed)\b"
);
re!(
    UNIX_DATE,
    r"\b(Mon|Tue|Wed|Thu|Fri|Sat|Sun)\s+(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\s+(\d{1,2})\s+(\d{2}:\d{2}:\d{2}(?:\.\d+)?)\s+([A-Z]{2,5}|[+-]\d{4})\s+(\d{4})\b"
);
re!(URL_RE, r#"(?i)\b(?:https?|ftp|ssh|ws|wss)://[^\s<>"']+"#);
re!(EMAIL, r"(?i)\b[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}\b");
re!(MAC, r"(?i)\b(?:[0-9a-f]{2}[:-]){5}[0-9a-f]{2}\b");
re!(
    IPV6,
    r"(?i)(?:^|[^\w:])((?:(?:[0-9a-f]{1,4}:){7}[0-9a-f]{1,4}|(?:[0-9a-f]{1,4}:)*[0-9a-f]{0,4}::(?:[0-9a-f]{0,4}:)*[0-9a-f]{0,4})(?:%[A-Za-z0-9._-]+)?)(?![\w:])"
);
re!(IPV4, r"\b(?:\d{1,3}\.){3}\d{1,3}(?:/(?:[12]?\d|3[0-2]))?\b");
re!(
    UUID,
    r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\b"
);
re!(
    HASH,
    r"(?i)\b(?:sha(?:1|224|256|384|512):)?[0-9a-f]{7,64}\b"
);
re!(HEX, r"(?i)\b0x[0-9a-f]+\b");
re!(JSON_KEY, r#"(["'][A-Za-z_][^"']*["'])\s*:"#);
re!(DOUBLE_STRING, r#""(?:\\.|[^"\\])*""#);
re!(
    SINGLE_STRING,
    r"(?:^|[^\w\p{L}])('(?:\\.|[^'\\])*')(?![\w\p{L}])"
);
re!(ENV_VAR, r"\$\{?[A-Za-z_][A-Za-z0-9_]*\}?");
re!(
    OPTION_FLAG,
    r"(?:^|[\s\[|])(--?[A-Za-z][\w-]*)(?=[\s=,\]]|$)"
);
re!(ASSIGN_KEY, r"(?:^|[\s,{])([A-Za-z_][\w.-]*)(?=\s*=)");
re!(
    PATH_ABS,
    r#"(?:^|[\s=(\[{'"])((?:~|\.{1,2})?/(?:[\w\p{L}.@%+,-]+/)*[\w\p{L}.@%+,-]+/?)"#
);
re!(
    PATH_REL,
    r#"(?:^|[\s=(\[{'"])(?!HTTP/\d|(?:req|ops)/s\b)(?=[\w\p{L}.@%+,/-]*\p{L})((?:[\w\p{L}.@%+,-]+/)+[\w\p{L}.@%+,-]*)"#
);
re!(TILDE, r"(?:^|\s)(~)(?=\s|$)");
re!(WIN_PATH, r"\b[A-Za-z]:\\(?:[^\\\s]+\\)*[^\\\s]*\b");
re!(
    FILE_EXT,
    r"(?i)(?:^|[^\w\p{L}])([\w\p{L}@+-][\w\p{L}.@+-]*\.(?:bash|c|cc|conf|cpp|css|csv|go|h|hpp|html|ini|java|js|json|jsx|lock|log|md|mjs|py|rs|sh|sql|toml|ts|tsx|txt|xml|ya?ml|zsh))\b"
);
re!(
    DOMAIN,
    r"(?i)\b(?:(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+(?:com|net|org|io|dev|app|ai|cn|co|me|info|cloud|local|internal|lan|localdomain)|localhost)\b(?![.-]\w)"
);
re!(
    HTTP_METHOD,
    r"\b(?:CONNECT|DELETE|GET|HEAD|OPTIONS|PATCH|POST|PUT|TRACE)\b"
);
re!(HTTP_VERSION, r"\bHTTP/\d(?:\.\d)?\b");
re!(HTTP_STATUS, r"\bHTTP/\d(?:\.\d)?\s+([1-5]\d{2})\b");
re!(GIT_STATUS, r"^([ MADRCU?!]{1,2})(?=\s+\S)");
re!(GLYPH_OK, r"[✓✔✅]");
re!(GLYPH_FAIL, r"[✗✘❌⛔🚫]");
re!(GLYPH_WARN, r"⚠");
re!(GLYPH_ARROW, r"[→➜➔⇒▶►]");
re!(TAG_TODO, r"\b(?:TODO|FIXME|XXX|HACK|BUG)\b");
re!(TAG_NOTE, r"\bNOTE\b");
re!(SIGNAL, r"\bSIG[A-Z]{2,8}\b");
re!(
    LEVEL_ROSE,
    r"(?i)\b(?:alert|crit(?:ical)?|emerg(?:ency)?|fatal|panic|segfault|traceback|aborted|corrupt(?:ed|ion)?|CrashLoopBackOff|ImagePullBackOff|ErrImagePull|OOMKilled|Evicted)\b"
);
re!(
    LEVEL_RED,
    r"(?i)\b(?:bad|cannot|can't|couldn't|denied|error|errors|exception|fail(?:ed|ure|ures|ing)?|forbidden|incorrect|invalid|missing|no|not|refused|rejected|timeout|timed out|unable|unhealthy|unreachable|unsupported|wrong|NotReady|BackOff|Degraded)\b"
);
re!(
    LEVEL_AMBER,
    r"(?i)\b(?:caution|closed|deprecated|disconnected|exited|killed|terminated|terminating|unstable|warn(?:ing)?|paused|ContainerCreating|PodInitializing|Init:\d+/\d+)\b"
);
re!(
    LEVEL_CORAL,
    r"(?i)\b(?:pending|queued|retrying|starting|waiting|restarting|updating|creating|scheduled|in progress)\b"
);
re!(
    LEVEL_GREEN,
    r"(?i)\b(?:active|available|completed?|connected|correct|done|enabled|healthy|loaded|ok|okay|online|pass(?:ed)?|ready|running|succe(?:ss|eded|ssful|ssfully)|supported|valid|yes)\b"
);
re!(LEVEL_UP, r"\bUp\b");
re!(LEVEL_SLATE, r"(?i)\b(?:debug|trace|verbose)\b");
re!(
    LEVEL_BLUE,
    r"(?i)\b(?:info|notice|access|authentication|connection|disconnection|login|logout|password|permissions?)\b"
);
re!(
    LEVEL_GRAY,
    r"(?i)\b(?:cancelled|canceled|disabled|inactive|dead|offline|skipped|stopped|unknown)\b"
);
re!(
    ISO_DATETIME,
    r"\b(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)\b"
);
re!(DATE_YMD, r"\b\d{4}[-/]\d{1,2}[-/]\d{1,2}\b");
re!(DATE_MDY, r"\b\d{1,2}/\d{1,2}/\d{4}\b");
re!(FILE_POS, r"\.\w{1,5}:(\d+)(?::(\d+))?\b");
re!(
    MONTH,
    r"\b(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\b"
);
re!(WEEKDAY, r"\b(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun)\b");
re!(
    CLOCK,
    r"\b\d{1,2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2}|\s?[AP]M)?\b"
);
re!(VERSION, r"\bv?\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?\b");
re!(SCIENTIFIC, r"(?i)\b\d+(?:\.\d+)?e[+-]?\d+\b");
re!(
    MEASURE,
    r"\b\d+(?:\.\d+)?\s?(?:B|GB|GiB|KB|KiB|MB|MiB|TB|TiB|[KMGTP]|bps|d|fps|h|kHz|MHz|GHz|min|ms|ns|ops|req/s|s|µs)(?![\w])"
);
re!(
    PERCENT,
    r"(?:^|[^\w.])([-+]?\d+(?:\.\d+)?(?:%|°[CF]?))(?![\w])"
);
re!(DURATION, r"\b(?:\d+[dhms])+(?:\d+ms)?\b");
re!(BOOLEAN, r"(?i)\b(?:false|null|nil|none|true|undefined)\b");
re!(THOUSANDS, r"\b\d{1,3}(?:,\d{3})+(?:\.\d+)?\b");
re!(NEGATIVE, r"(?:^|[\s=(\[,])(-\d+(?:\.\d+)?)\b");
re!(NUMBER, r"\b\d+(?:\.\d+)?\b");
re!(OPTION_VALUE, r"\s--?[\w-]+=(\S+)");
re!(YAML_KEY, r"^\s*(?:-\s+)?([A-Za-z_][\w.-]*)\s*:(?:\s|$)");
re!(
    OPERATOR,
    r"-->|<--|&&|\|\||>>|<<|=>|->|::|==|!=|<=|>=|\+=|-=|\*\*|[|;&<>=:?*!^~]"
);
re!(PLUS_MINUS, r"(?:^|\s)([-+])(?=\s|$)");

#[derive(Clone, Copy)]
struct Palette {
    rose: u32,
    red: u32,
    coral: u32,
    orange: u32,
    amber: u32,
    yellow: u32,
    gold: u32,
    lime: u32,
    green: u32,
    mint: u32,
    cyan: u32,
    sky: u32,
    blue: u32,
    violet: u32,
    purple: u32,
    orchid: u32,
    pink: u32,
    slate: u32,
    gray: u32,
}

const DARK: Palette = Palette {
    rose: 0xff6188,
    red: 0xff5c57,
    coral: 0xff7f50,
    orange: 0xfd971f,
    amber: 0xffb454,
    yellow: 0xe6db74,
    gold: 0xffd866,
    lime: 0xa6e22e,
    green: 0x3fd463,
    mint: 0x5fd7c0,
    cyan: 0x66d9ef,
    sky: 0x7fb4ff,
    blue: 0x6796e6,
    violet: 0xab9df2,
    purple: 0xae81ff,
    orchid: 0xda70d6,
    pink: 0xf78fb3,
    slate: 0x8a9bb0,
    gray: 0x8c8c8c,
};

const LIGHT: Palette = Palette {
    rose: 0xd6336c,
    red: 0xd32f2f,
    coral: 0xc93d0a,
    orange: 0xb85208,
    amber: 0x9a6600,
    yellow: 0x8a7000,
    gold: 0x9a6b00,
    lime: 0x4f7d00,
    green: 0x22804e,
    mint: 0x0b7f70,
    cyan: 0x0a7ea4,
    sky: 0x1a6fd0,
    blue: 0x1e5bb8,
    violet: 0x6f42c1,
    purple: 0x7e3fbf,
    orchid: 0xb23fb2,
    pink: 0xc2185b,
    slate: 0x5b6b7b,
    gray: 0x767676,
};

struct Bands {
    header: u32,
    error: u32,
    warn: u32,
    added: u32,
    removed: u32,
}

fn is_light(bg: u32) -> bool {
    let r = (bg >> 16) & 0xff;
    let g = (bg >> 8) & 0xff;
    let b = bg & 0xff;
    (r * 299 + g * 587 + b * 114) / 1000 > 128
}

fn blend(base: u32, color: u32, alpha: f64) -> u32 {
    let channel = |value: u32, shift: u32| ((value >> shift) & 0xff) as f64;
    let mix = |shift: u32| {
        let b = channel(base, shift);
        let c = channel(color, shift);
        (b + (c - b) * alpha).round() as u32
    };
    (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

fn bands_for(bg: u32, palette: &Palette) -> Bands {
    let strength = if is_light(bg) { 0.7 } else { 1.0 };
    Bands {
        header: blend(bg, palette.sky, 0.09 * strength),
        error: blend(bg, palette.red, 0.13 * strength),
        warn: blend(bg, palette.amber, 0.11 * strength),
        added: blend(bg, palette.lime, 0.11 * strength),
        removed: blend(bg, palette.red, 0.11 * strength),
    }
}

struct CacheEntry {
    term_bg: u32,
    engine: u8,
    text: String,
    last_used: u64,
    line: Arc<SemanticLine>,
}

struct SemanticCache {
    entries: HashMap<u64, Vec<CacheEntry>>,
    count: usize,
    tick: u64,
}

impl SemanticCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            count: 0,
            tick: 0,
        }
    }

    fn hash_key(term_bg: u32, engine: u8, text: &str) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        let mut mix = |bytes: &[u8]| {
            for byte in bytes {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x100000001b3);
            }
        };
        mix(&term_bg.to_le_bytes());
        mix(&[engine]);
        mix(text.as_bytes());
        hash
    }

    fn get(&mut self, term_bg: u32, engine: u8, text: &str) -> Option<Arc<SemanticLine>> {
        let hash = Self::hash_key(term_bg, engine, text);
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let bucket = self.entries.get_mut(&hash)?;
        let entry = bucket.iter_mut().find(|entry| {
            entry.term_bg == term_bg && entry.engine == engine && entry.text == text
        })?;
        entry.last_used = tick;
        Some(entry.line.clone())
    }

    fn insert(&mut self, term_bg: u32, engine: u8, text: &str, line: Arc<SemanticLine>) {
        if self.count >= 2048 {
            self.evict_oldest_half();
        }
        let hash = Self::hash_key(term_bg, engine, text);
        self.tick = self.tick.wrapping_add(1);
        let bucket = self.entries.entry(hash).or_default();
        if let Some(entry) = bucket
            .iter_mut()
            .find(|entry| entry.term_bg == term_bg && entry.engine == engine && entry.text == text)
        {
            entry.line = line;
            entry.last_used = self.tick;
            return;
        }
        bucket.push(CacheEntry {
            term_bg,
            engine,
            text: text.to_string(),
            last_used: self.tick,
            line,
        });
        self.count += 1;
    }

    fn evict_oldest_half(&mut self) {
        let mut all: Vec<(u64, CacheEntry)> = self
            .entries
            .drain()
            .flat_map(|(hash, bucket)| bucket.into_iter().map(move |entry| (hash, entry)))
            .collect();
        all.sort_by_key(|(_, entry)| entry.last_used);
        let keep = all.len() / 2;
        let drop_count = all.len() - keep;
        for (hash, entry) in all.into_iter().skip(drop_count) {
            self.entries.entry(hash).or_default().push(entry);
        }
        self.count = keep;
    }
}

static CACHE: LazyLock<Mutex<SemanticCache>> = LazyLock::new(|| Mutex::new(SemanticCache::new()));
static EMPTY_LINE: LazyLock<Arc<SemanticLine>> =
    LazyLock::new(|| Arc::new(SemanticLine::default()));

pub fn semantic_line(text: &str, term_bg: u32, mode: ThemeMode) -> Arc<SemanticLine> {
    if text.is_empty() || text.len() > 4000 {
        return EMPTY_LINE.clone();
    }
    let engine = match mode {
        ThemeMode::SerialxDark | ThemeMode::SerialxLight => 1,
        ThemeMode::Dark | ThemeMode::Light => 0,
    };
    if let Some(line) = CACHE.lock().get(term_bg, engine, text) {
        return line;
    }
    let line = Arc::new(match mode {
        ThemeMode::SerialxDark => serialx_line(text, false),
        ThemeMode::SerialxLight => serialx_line(text, true),
        ThemeMode::Dark | ThemeMode::Light => {
            let palette = if is_light(term_bg) { LIGHT } else { DARK };
            let bands = bands_for(term_bg, &palette);
            windterm_line(text, &palette, &bands)
        }
    });
    CACHE.lock().insert(term_bg, engine, text, line.clone());
    line
}

pub use crate::terminal_prompt::shell_prompt_end;

fn is_table_header(text: &str) -> bool {
    if HEADER_PUNCT.is_match(text).unwrap_or(false) {
        return false;
    }
    let trimmed = text.trim();
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.len() < 3 {
        return false;
    }
    if !HEADER_SPACES.is_match(trimmed).unwrap_or(false)
        && HEADER_LOWER.is_match(trimmed).unwrap_or(false)
    {
        return false;
    }
    let mut capitalized = 0usize;
    for token in &tokens {
        if HEADER_TOKEN.is_match(token).unwrap_or(false) {
            capitalized += 1;
        } else if !HEADER_SHORT.is_match(token).unwrap_or(false) {
            return false;
        }
    }
    capitalized * 3 >= tokens.len() * 2
}

struct Builder<'a> {
    text: &'a str,
    palette: Palette,
    bands: Bands,
    claimed: Vec<bool>,
    ranges: Vec<SemanticRange>,
    band: Option<u32>,
}

impl<'a> Builder<'a> {
    fn new(text: &'a str, palette: Palette, bands: Bands) -> Self {
        Self {
            text,
            palette,
            bands,
            claimed: vec![false; text.len()],
            ranges: Vec::new(),
            band: None,
        }
    }

    fn add(&mut self, start: usize, end: usize, color: u32, underline: bool) {
        let end = end.min(self.text.len());
        if end <= start || self.ranges.len() >= 240 {
            return;
        }
        if self.claimed[start..end].iter().any(|claimed| *claimed) {
            return;
        }
        self.claimed[start..end].fill(true);
        self.ranges.push(SemanticRange {
            start,
            end,
            color,
            underline,
            background: None,
        });
    }

    fn add_matches(&mut self, pattern: &Regex, color: u32, underline: bool) {
        for matched in pattern.find_iter(self.text).flatten() {
            self.add(matched.start(), matched.end(), color, underline);
        }
    }

    fn add_captures(&mut self, pattern: &Regex, capture: usize, color: u32) {
        for caps in pattern.captures_iter(self.text).flatten() {
            if let Some(matched) = caps.get(capture) {
                self.add(matched.start(), matched.end(), color, false);
            }
        }
    }

    fn add_capture_trimmed(&mut self, caps: &Captures<'_, str>, capture: usize, color: u32) {
        if let Some(matched) = caps.get(capture) {
            let slice = matched.as_str();
            let trimmed = slice.trim();
            if trimmed.is_empty() {
                return;
            }
            let lead = slice.len() - slice.trim_start().len();
            let start = matched.start() + lead;
            self.add(start, start + trimmed.len(), color, false);
        }
    }

    fn add_color_runs<F>(&mut self, base: usize, token: &str, color_at: F)
    where
        F: Fn(usize, char) -> u32,
    {
        let chars: Vec<char> = token.chars().collect();
        if chars.is_empty() {
            return;
        }
        let mut run_byte = 0usize;
        let mut run_color = color_at(0, chars[0]);
        let mut byte_pos = 0usize;
        for (index, ch) in chars.iter().enumerate() {
            let color = color_at(index, *ch);
            if index > 0 && color != run_color {
                self.add(base + run_byte, base + byte_pos, run_color, false);
                run_byte = byte_pos;
                run_color = color;
            }
            byte_pos += ch.len_utf8();
        }
        self.add(base + run_byte, base + byte_pos, run_color, false);
    }

    fn git_status_color(&self, status: &str) -> u32 {
        let c = &self.palette;
        if status.contains('D') {
            c.red
        } else if status.contains('?') {
            c.cyan
        } else if status.contains('A') {
            c.green
        } else if status.contains('R') || status.contains('C') {
            c.violet
        } else if status.contains('U') {
            c.rose
        } else {
            c.amber
        }
    }

    fn finish(mut self) -> SemanticLine {
        self.ranges.sort_by_key(|range| range.start);
        let mut merged: Vec<SemanticRange> = Vec::with_capacity(self.ranges.len());
        for range in self.ranges {
            if let Some(last) = merged.last_mut()
                && last.end == range.start
                && last.color == range.color
                && last.underline == range.underline
                && last.background == range.background
            {
                last.end = range.end;
                continue;
            }
            merged.push(range);
        }
        SemanticLine {
            ranges: merged,
            band: self.band,
        }
    }
}

fn windterm_line(text: &str, palette: &Palette, bands: &Bands) -> SemanticLine {
    let mut b = Builder::new(
        text,
        *palette,
        Bands {
            header: bands.header,
            error: bands.error,
            warn: bands.warn,
            added: bands.added,
            removed: bands.removed,
        },
    );
    let c = *palette;

    let starts_with_unix_permissions = PERMISSION_LINE.is_match(text).unwrap_or(false);
    let starts_with_powershell_mode = POWERSHELL_MODE_LINE.is_match(text).unwrap_or(false);
    let mut whole_line = true;
    if DIFF_HUNK.is_match(text).unwrap_or(false) {
        b.add(0, text.len(), c.cyan, false);
    } else if DIFF_ADD.is_match(text).unwrap_or(false) {
        b.add(0, text.len(), c.lime, false);
        b.band = Some(b.bands.added);
    } else if DIFF_REMOVE.is_match(text).unwrap_or(false)
        && !starts_with_unix_permissions
        && !starts_with_powershell_mode
        && !YAML_LIST.is_match(text).unwrap_or(false)
    {
        b.add(0, text.len(), c.red, false);
        b.band = Some(b.bands.removed);
    } else if DIFF_HEADER.is_match(text).unwrap_or(false) {
        b.add(0, text.len(), c.slate, false);
    } else if COMMENT_LINE.is_match(text).unwrap_or(false) {
        b.add(0, text.len(), c.gray, false);
    } else if SECTION_LINE.is_match(text).unwrap_or(false) {
        b.add(0, text.len(), c.violet, false);
    } else if is_table_header(text) {
        b.add(0, text.len(), c.sky, false);
        b.band = Some(b.bands.header);
    } else {
        whole_line = false;
    }

    if b.band.is_none() {
        if ERROR_BAND.is_match(text).unwrap_or(false) {
            b.band = Some(b.bands.error);
        } else if WARN_BAND.is_match(text).unwrap_or(false) {
            b.band = Some(b.bands.warn);
        }
    }

    // ls -l mode strings.
    for caps in PERMISSION_IN_LINE.captures_iter(text).flatten() {
        if let Some(token) = caps.get(1) {
            let base = token.start();
            let value = token.as_str().to_string();
            b.add_color_runs(base, &value, |index, ch| {
                permission_bit_color(&c, index, ch)
            });
        }
    }
    for caps in POWERSHELL_MODE.captures_iter(text).flatten() {
        if let Some(token) = caps.get(1) {
            let base = token.start();
            let value = token.as_str().to_string();
            b.add_color_runs(base, &value, |_, ch| powershell_mode_color(&c, ch));
        }
    }
    if starts_with_unix_permissions && let Ok(Some(caps)) = LS_COLUMNS.captures(text) {
        if let Some(owner) = caps.get(1) {
            b.add(owner.start(), owner.end(), c.lime, false);
        }
        if let Some(group) = caps.get(2) {
            b.add(group.start(), group.end(), c.mint, false);
        }
    }

    // Shell prompts.
    let mut command_from: Option<usize> = None;
    let windows_prompt = if whole_line {
        None
    } else {
        WINDOWS_PROMPT.captures(text).ok().flatten()
    };
    let user_prompt = if whole_line || windows_prompt.is_some() {
        None
    } else {
        USER_PROMPT.captures(text).ok().flatten()
    };
    if let Some(caps) = windows_prompt {
        if let Some(m) = caps.get(1) {
            b.add(m.start(), m.end(), c.mint, false);
        }
        let path = caps.get(2).or_else(|| caps.get(3));
        if let Some(m) = path {
            b.add(m.start(), m.end(), c.yellow, false);
        }
        if let Some(m) = caps.get(0) {
            b.add(m.end() - 1, m.end(), c.rose, false);
            command_from = Some(m.end());
        }
    } else if let Some(caps) = user_prompt {
        if let Some(m) = caps.get(1) {
            let color = if m.as_str() == "root" { c.red } else { c.lime };
            b.add(m.start(), m.end(), color, false);
        }
        if let Some(m) = caps.get(2) {
            b.add(m.start(), m.end(), c.mint, false);
        }
        b.add_capture_trimmed(&caps, 3, c.yellow);
        if let Some(m) = caps.get(4) {
            b.add(m.start(), m.end(), c.rose, false);
        }
        if let Some(m) = caps.get(0) {
            command_from = Some(m.end());
        }
    } else if !whole_line && let Ok(Some(caps)) = BARE_PROMPT.captures(text) {
        let has_prefix = caps.get(1).is_some();
        let sign = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        if has_prefix || sign != "#" {
            if let Some(prefix) = caps.get(1) {
                let trimmed_len = prefix.as_str().trim_end().len();
                b.add(
                    prefix.start(),
                    prefix.start() + trimmed_len,
                    c.yellow,
                    false,
                );
            }
            if let Some(sign) = caps.get(2) {
                b.add(sign.start(), sign.end(), c.rose, false);
            }
            if let Some(m) = caps.get(0) {
                command_from = Some(m.end());
            }
        }
    }
    if let Some(from) = command_from {
        if from < b.claimed.len() {
            b.claimed[from..].fill(true);
        }
        return b.finish();
    }

    b.add_captures(&BUILD_VERB, 1, c.sky);
    b.add_captures(&BUILD_DONE, 1, c.green);

    // Traditional date result.
    for caps in UNIX_DATE.captures_iter(text).flatten() {
        for (index, color) in [
            (1, c.orchid),
            (2, c.orchid),
            (3, c.purple),
            (4, c.green),
            (5, c.slate),
            (6, c.purple),
        ] {
            if let Some(m) = caps.get(index) {
                b.add(m.start(), m.end(), color, false);
            }
        }
    }

    // Structured data and network locations.
    b.add_matches(&URL_RE, c.sky, true);
    b.add_matches(&EMAIL, c.cyan, true);
    b.add_matches(&MAC, c.mint, false);
    b.add_captures(&IPV6, 1, c.mint);
    b.add_matches(&IPV4, c.mint, false);
    b.add_matches(&UUID, c.orchid, false);
    b.add_matches(&HASH, c.pink, false);
    b.add_matches(&HEX, c.purple, false);

    // JSON/config keys, strings, env vars, options, assignments.
    b.add_captures(&JSON_KEY, 1, c.sky);
    b.add_matches(&DOUBLE_STRING, c.gold, false);
    b.add_captures(&SINGLE_STRING, 1, c.gold);
    b.add_matches(&ENV_VAR, c.coral, false);
    b.add_captures(&OPTION_FLAG, 1, c.orange);
    b.add_captures(&ASSIGN_KEY, 1, c.sky);

    // Paths, filenames, domains.
    b.add_captures(&PATH_ABS, 1, c.yellow);
    b.add_captures(&PATH_REL, 1, c.yellow);
    b.add_captures(&TILDE, 1, c.yellow);
    b.add_matches(&WIN_PATH, c.yellow, false);
    b.add_captures(&FILE_EXT, 1, c.yellow);
    b.add_matches(&DOMAIN, c.mint, false);

    // HTTP.
    b.add_matches(&HTTP_METHOD, c.cyan, false);
    b.add_matches(&HTTP_VERSION, c.slate, false);
    for caps in HTTP_STATUS.captures_iter(text).flatten() {
        if let Some(code) = caps.get(1) {
            let family = code.as_str().chars().next().unwrap_or('0');
            let color = match family {
                '2' => c.green,
                '3' => c.cyan,
                '4' => c.orange,
                '5' => c.red,
                _ => c.gray,
            };
            b.add(code.start(), code.end(), color, false);
        }
    }

    // Git porcelain status columns.
    if let Ok(Some(caps)) = GIT_STATUS.captures(text)
        && let Some(status) = caps.get(1)
        && !status.as_str().trim().is_empty()
    {
        let color = b.git_status_color(status.as_str());
        b.add(0, status.end(), color, false);
    }

    // Status glyphs and annotation tags.
    b.add_matches(&GLYPH_OK, c.green, false);
    b.add_matches(&GLYPH_FAIL, c.red, false);
    b.add_matches(&GLYPH_WARN, c.amber, false);
    b.add_matches(&GLYPH_ARROW, c.lime, false);
    b.add_matches(&TAG_TODO, c.amber, false);
    b.add_matches(&TAG_NOTE, c.blue, false);
    b.add_matches(&SIGNAL, c.rose, false);

    // Log levels and lifecycle states.
    for (pattern, color) in [
        (&*LEVEL_ROSE, c.rose),
        (&*LEVEL_RED, c.red),
        (&*LEVEL_AMBER, c.amber),
        (&*LEVEL_CORAL, c.coral),
        (&*LEVEL_GREEN, c.green),
        (&*LEVEL_UP, c.green),
        (&*LEVEL_SLATE, c.slate),
        (&*LEVEL_BLUE, c.blue),
        (&*LEVEL_GRAY, c.gray),
    ] {
        for matched in pattern.find_iter(text).flatten() {
            b.add(matched.start(), matched.end(), color, false);
        }
    }

    // Dates, times, versions and measured values.
    for caps in ISO_DATETIME.captures_iter(text).flatten() {
        if let Some(m) = caps.get(1) {
            b.add(m.start(), m.end(), c.orchid, false);
        }
        if let Some(m) = caps.get(2) {
            b.add(m.start(), m.end(), c.green, false);
        }
    }
    b.add_matches(&DATE_YMD, c.orchid, false);
    b.add_matches(&DATE_MDY, c.orchid, false);
    for caps in FILE_POS.captures_iter(text).flatten() {
        if let Some(m) = caps.get(1) {
            b.add(m.start(), m.end(), c.purple, false);
        }
        if let Some(m) = caps.get(2) {
            b.add(m.start(), m.end(), c.purple, false);
        }
    }
    b.add_matches(&MONTH, c.orchid, false);
    b.add_matches(&WEEKDAY, c.orchid, false);
    b.add_matches(&CLOCK, c.green, false);
    b.add_matches(&VERSION, c.violet, false);
    b.add_matches(&SCIENTIFIC, c.purple, false);
    b.add_matches(&MEASURE, c.amber, false);
    b.add_captures(&PERCENT, 1, c.amber);
    b.add_matches(&DURATION, c.amber, false);
    b.add_matches(&BOOLEAN, c.purple, false);

    // Otherwise-unclassified numeric values.
    b.add_matches(&THOUSANDS, c.purple, false);
    b.add_captures(&NEGATIVE, 1, c.purple);
    b.add_matches(&NUMBER, c.purple, false);

    // Option values, YAML keys and HTTP header names.
    b.add_captures(&OPTION_VALUE, 1, c.sky);
    b.add_captures(&YAML_KEY, 1, c.sky);

    // Operators and brackets last.
    if text.len() <= 1000 {
        b.add_matches(&OPERATOR, c.lime, false);
        b.add_captures(&PLUS_MINUS, 1, c.lime);
        let bracket_levels = [c.lime, c.orchid, c.blue];
        let mut depth = 0usize;
        for (index, ch) in text.char_indices() {
            let len = ch.len_utf8();
            if matches!(ch, '(' | '[' | '{') {
                b.add(
                    index,
                    index + len,
                    bracket_levels[depth % bracket_levels.len()],
                    false,
                );
                depth += 1;
            } else if matches!(ch, ')' | ']' | '}') {
                depth = depth.saturating_sub(1);
                b.add(
                    index,
                    index + len,
                    bracket_levels[depth % bracket_levels.len()],
                    false,
                );
            }
        }
    }

    b.finish()
}

fn permission_bit_color(c: &Palette, index: usize, ch: char) -> u32 {
    if index == 0 {
        return if ch == '-' { c.gray } else { c.purple };
    }
    if index > 9 {
        return c.gray;
    }
    match ch {
        'r' => c.sky,
        'w' => c.amber,
        '-' => c.gray,
        _ => c.red,
    }
}

fn powershell_mode_color(c: &Palette, ch: char) -> u32 {
    match ch {
        'd' => c.purple,
        'a' => c.sky,
        'r' => c.amber,
        'h' => c.slate,
        's' => c.red,
        'l' => c.mint,
        _ => c.gray,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_shell_prompts() {
        assert!(shell_prompt_end("user@host:/tmp$ ls").is_some());
        assert!(shell_prompt_end("PS C:\\Users\\x> ls").is_some());
        assert!(shell_prompt_end("# comment").is_none());
        assert!(shell_prompt_end("plain output").is_none());
    }

    #[test]
    fn colors_urls_and_numbers() {
        let line = semantic_line("GET https://example.com/a 200", 0x1f1f1f, ThemeMode::Dark);
        assert!(line.ranges.iter().any(|r| {
            &"GET https://example.com/a 200"[r.start..r.end] == "https://example.com/a"
        }));
        let url = line
            .ranges
            .iter()
            .find(|r| &"GET https://example.com/a 200"[r.start..r.end] == "https://example.com/a")
            .unwrap();
        assert!(url.underline);
    }

    #[test]
    fn bands_diff_lines() {
        let line = semantic_line("+ added line", 0x1f1f1f, ThemeMode::Dark);
        assert!(line.band.is_some());
        assert!(line.ranges.iter().any(|r| r.color == DARK.lime));
        let removed = semantic_line("-removed line", 0x1f1f1f, ThemeMode::Dark);
        assert!(removed.band.is_some());
        assert!(removed.ranges.iter().any(|r| r.color == DARK.red));
    }

    #[test]
    fn leaves_prompt_input_plain() {
        let text = "user@host:~$ ls -la";
        let line = semantic_line(text, 0x1f1f1f, ThemeMode::Dark);
        let dollar = text.find('$').unwrap();
        assert!(
            line.ranges
                .iter()
                .any(|r| r.start <= dollar && r.end > dollar && r.color == DARK.rose)
        );
        assert!(!line.ranges.iter().any(|r| r.start >= dollar + 2));
    }

    #[test]
    fn colors_ls_permissions_bit_by_bit() {
        let line = semantic_line(
            "-rwxr-xr-x 2 root root 4096 file.txt",
            0x1f1f1f,
            ThemeMode::Dark,
        );
        assert!(line.ranges.iter().any(|r| r.color == DARK.purple));
        assert!(line.ranges.iter().any(|r| r.color == DARK.amber));
    }
}
