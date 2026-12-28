//! Semantic highlighting engine for the two serialX themes.
//!
//! Ported from `src/serialxHighlight.ts`: characters are claimed layer by layer
//! following an ordered pattern list, where earlier patterns take precedence.
//! Within one pattern, named capture groups can split spans into finer roles
//! such as digits/letters/separators, value/unit, or permission bits.
//! Unlike the WindTerm engine, no full-line background bands are produced.

use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::semantic::{SemanticLine, SemanticRange};

#[derive(Clone, Copy)]
struct Ink {
    dark: u32,
    light: u32,
    ground: Option<(u32, u32)>,
    underlined: bool,
}

const fn ink(dark: u32, light: u32) -> Ink {
    Ink {
        dark,
        light,
        ground: None,
        underlined: false,
    }
}

const fn underlined(base: Ink) -> Ink {
    Ink {
        underlined: true,
        ..base
    }
}

const fn on(base: Ink, ground: Ink) -> Ink {
    Ink {
        ground: Some((ground.dark, ground.light)),
        ..base
    }
}

const RED: Ink = ink(0xff6b6b, 0xc62828);
const CORAL: Ink = ink(0xff8a80, 0xd84a3a);
const ORANGE: Ink = ink(0xff9f5a, 0xc65a10);
const PEACH: Ink = ink(0xffb08a, 0xc66a2b);
const AMBER: Ink = ink(0xffb454, 0xb45f06);
const SAFFRON: Ink = ink(0xffd166, 0xa37b00);
const GOLD: Ink = ink(0xf0c674, 0xa8730f);
const SAND: Ink = ink(0xe0b070, 0x9c6f1d);
const LIME: Ink = ink(0xb8e05a, 0x6a8f0e);
const CHARTREUSE: Ink = ink(0xc3e88d, 0x5c8a12);
const GREEN: Ink = ink(0x5be49b, 0x1f8a4c);
const MINT: Ink = ink(0x8ee6b0, 0x2e9e6a);
const TEAL: Ink = ink(0x4fd1c5, 0x0f8a8a);
const AQUA: Ink = ink(0x6fdccf, 0x0f8f83);
const CYAN: Ink = ink(0x5fd1d8, 0x1a8a96);
const SKY: Ink = ink(0x7dc4ff, 0x1a6fc0);
const BLUE: Ink = ink(0x7aa2f7, 0x2f6fd6);
const STEEL: Ink = ink(0x82aaff, 0x3b6fd1);
const PERIWINKLE: Ink = ink(0x9aa5ff, 0x4b5ccf);
const INDIGO: Ink = ink(0x8b87ff, 0x5b57d8);
const VIOLET: Ink = ink(0xb48cff, 0x6f42c1);
const LILAC: Ink = ink(0xc8a2ff, 0x7e57c2);
const ORCHID: Ink = ink(0xd18aff, 0x8e24aa);
const MAGENTA: Ink = ink(0xe08ae8, 0xa03cb8);
const PINK: Ink = ink(0xff8ad0, 0xc2409c);
const ROSE: Ink = ink(0xff8fa3, 0xc2185b);
const GREY: Ink = ink(0x6b7385, 0x8a8f9c);
const DIM: Ink = ink(0x5d6475, 0xa0a4ad);
const SILVER: Ink = ink(0x9aa3b5, 0x6b7280);
const WHITE: Ink = ink(0xc8cdd8, 0x3b3b42);
const PAGE: Ink = ink(0x0b0d11, 0xffffff);

fn role_ink(role: &str) -> Ink {
    match role {
        "error" => RED,
        "warning" => AMBER,
        "info" => SKY,
        "debug" => VIOLET,
        "trace" => GREY,
        "success" => GREEN,
        "true" => MINT,
        "null" => ROSE,
        "date" => ORCHID,
        "time" => BLUE,
        "zone" => CORAL,
        "timeSeparator" => DIM,
        "uptime" => PERIWINKLE,
        "number" => CYAN,
        "percent" => SAFFRON,
        "duration" => BLUE,
        "durationUnit" => MAGENTA,
        "size" => AQUA,
        "sizeUnit" => PEACH,
        "measure" => CHARTREUSE,
        "measureUnit" => SAND,
        "version" => LIME,
        "hexPrefix" => CORAL,
        "hexDigit" => STEEL,
        "hexLetter" => LILAC,
        "hexByte" => TEAL,
        "ipDigit" => STEEL,
        "ipLetter" => ORCHID,
        "ipSeparator" => CORAL,
        "macDigit" => AQUA,
        "macLetter" => LILAC,
        "macSeparator" => DIM,
        "uuidDigit" => PERIWINKLE,
        "uuidLetter" => MAGENTA,
        "uuidSeparator" => DIM,
        "urlScheme" => TEAL,
        "urlHost" => underlined(STEEL),
        "urlPath" => PERIWINKLE,
        "queryKey" => ORCHID,
        "queryValue" => CYAN,
        "urlSymbol" => SILVER,
        "emailName" => underlined(GREEN),
        "emailSymbol" => CORAL,
        "emailDomain" => underlined(GREEN),
        "pathSegment" => GREEN,
        "pathSeparator" => GOLD,
        "sourceFile" => GOLD,
        "lineNumber" => CYAN,
        "processName" => PEACH,
        "processId" => CYAN,
        "processBracket" => CORAL,
        "tag" => TEAL,
        "tagBracket" => DIM,
        "key" => SILVER,
        "keySeparator" => WHITE,
        "jsonKey" => STEEL,
        "punctuation" => DIM,
        "quote" => SAND,
        "command" => ORANGE,
        "peripheral" => PINK,
        "checksum" => INDIGO,
        "constant" => GOLD,
        "httpGet" => on(PAGE, GREEN),
        "httpPost" => on(PAGE, AMBER),
        "httpPut" => on(PAGE, VIOLET),
        "httpDelete" => on(PAGE, RED),
        "httpOther" => on(PAGE, BLUE),
        "directory" => BLUE,
        "symlink" => TEAL,
        "executable" => GREEN,
        "fileName" => WHITE,
        "special" => MAGENTA,
        "permRead" => SAFFRON,
        "permWrite" => CORAL,
        "permExec" => GREEN,
        "user" => GOLD,
        "group" => SAND,
        "host" => STEEL,
        "prompt" => ORANGE,
        "flag" => PINK,
        _ => WHITE,
    }
}

#[derive(Clone, Copy)]
enum Fill {
    Solid(&'static str),
    Split(&'static str, &'static str, &'static str),
    Delimited(&'static str, &'static str, &'static str),
    Query,
    Level,
    Permissions,
}

const fn solid(role: &'static str) -> Fill {
    Fill::Solid(role)
}

const fn split(digit: &'static str, letter: &'static str, other: &'static str) -> Fill {
    Fill::Split(digit, letter, other)
}

const fn delimited(text: &'static str, delimiter: &'static str, delimiters: &'static str) -> Fill {
    Fill::Delimited(text, delimiter, delimiters)
}

const QUERY: Fill = Fill::Query;
const LEVEL: Fill = Fill::Level;
const PERMISSIONS: Fill = Fill::Permissions;

const TIME_FILL: Fill = delimited("time", "timeSeparator", ":.,");
const IP_FILL: Fill = split("ipDigit", "ipLetter", "ipSeparator");

const fn date_fill(delimiters: &'static str) -> Fill {
    delimited("date", "timeSeparator", delimiters)
}

const fn path_fill(delimiters: &'static str) -> Fill {
    delimited("pathSegment", "pathSeparator", delimiters)
}

fn level_role(word: &str) -> &'static str {
    match word.to_ascii_lowercase().as_str() {
        "e" | "err" | "error" | "fatal" | "critical" | "crit" | "panic" | "fail" | "failed"
        | "failure" | "assert" | "exception" | "traceback" | "emerg" | "alert" => "error",
        "w" | "wrn" | "warn" | "warning" => "warning",
        "i" | "inf" | "info" | "notice" => "info",
        "d" | "dbg" | "debug" => "debug",
        "v" | "trace" | "verbose" => "trace",
        _ => "success",
    }
}

fn apply_fill(fill: Fill, segment: &str, start: usize, owner: &mut [Option<&'static str>]) {
    let level = if matches!(fill, Fill::Level) {
        Some(level_role(segment))
    } else {
        None
    };
    let mut in_value = false;
    for (char_index, (byte_offset, ch)) in segment.char_indices().enumerate() {
        let role: &'static str = match fill {
            Fill::Solid(role) => role,
            Fill::Split(digit, letter, other) => {
                if ch.is_ascii_digit() {
                    digit
                } else if ch.is_ascii_alphabetic() {
                    letter
                } else {
                    other
                }
            }
            Fill::Delimited(text, delimiter, delimiters) => {
                if delimiters.contains(ch) {
                    delimiter
                } else {
                    text
                }
            }
            Fill::Query => {
                if ch == '&' {
                    in_value = false;
                    "urlSymbol"
                } else if ch == '=' && !in_value {
                    in_value = true;
                    "urlSymbol"
                } else if in_value {
                    "queryValue"
                } else {
                    "queryKey"
                }
            }
            Fill::Level => level.unwrap_or("info"),
            Fill::Permissions => {
                let index = char_index;
                if index == 0 {
                    match ch {
                        'd' => "directory",
                        'l' => "symlink",
                        '-' => "punctuation",
                        _ => "special",
                    }
                } else if index <= 9 {
                    match ch {
                        'r' => "permRead",
                        'w' => "permWrite",
                        'x' | 's' | 'S' | 't' | 'T' => "permExec",
                        _ => "punctuation",
                    }
                } else {
                    "punctuation"
                }
            }
        };
        let at = start + byte_offset;
        if let Some(slot) = owner.get_mut(at)
            && slot.is_none()
        {
            let end = (at + ch.len_utf8()).min(owner.len());
            for cell in &mut owner[at..end] {
                *cell = Some(role);
            }
        }
    }
}

struct Pattern {
    regex: Regex,
    fills: Vec<(&'static str, Fill)>,
}

fn compile(source: &str, case_insensitive: bool) -> Regex {
    let source = if case_insensitive {
        format!("(?i){source}")
    } else {
        source.to_string()
    };
    Regex::new(&source).expect("serialX coloring regex must compile")
}

fn pattern(source: &str, fills: Vec<(&'static str, Fill)>, case_insensitive: bool) -> Pattern {
    Pattern {
        regex: compile(source, case_insensitive),
        fills,
    }
}

fn whole(source: &str, fill: Fill, case_insensitive: bool) -> Pattern {
    pattern(source, vec![("", fill)], case_insensitive)
}

fn parts(source: &str, fills: Vec<(&'static str, Fill)>, case_insensitive: bool) -> Pattern {
    pattern(source, fills, case_insensitive)
}

const LS_COLUMNS: &str = r"\s+(?P<links>\d+)\s+(?P<user>[\w.$-]+)\s+(?P<group>[\w.$-]+)\s+(?P<size>\d+,\s+\d+|\d[\d,.]*[KMGTPE]?i?B?)\s+(?P<date>[^\s\d]{1,9}\.? {1,2}\d{1,2}|\d{1,2}月 {1,2}\d{1,2}日?|\d{4}-\d{2}-\d{2})\s+(?:(?P<time>\d{1,2}:\d{2}(?::\d{2})?(?:\.\d+)?)|(?P<year>\d{4}))(?: (?P<zone>[+-]\d{4}))?\s+";

fn listing(mode: &str, name: &str, extra: Vec<(&'static str, Fill)>) -> Pattern {
    let source = format!("^(?P<perm>{mode}[.+@]?){LS_COLUMNS}{name}$");
    let mut fills = vec![
        ("perm", PERMISSIONS),
        ("links", solid("number")),
        ("user", solid("user")),
        ("group", solid("group")),
        ("size", solid("size")),
        ("date", solid("date")),
        ("time", TIME_FILL),
        ("year", solid("date")),
        ("zone", solid("zone")),
    ];
    fills.extend(extra);
    parts(&source, fills, false)
}

fn prompt_fills() -> Vec<(&'static str, Fill)> {
    vec![
        ("user", solid("user")),
        ("at", solid("emailSymbol")),
        ("host", solid("host")),
        ("colon", solid("punctuation")),
        ("path", path_fill("/")),
        ("sigil", solid("prompt")),
    ]
}

static PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    vec![
        // ---- Directory listings ----
        listing(
            "l[-rwxsStT]{9}",
            "(?P<name>.+?) (?P<arrow>->) (?P<target>.+)",
            vec![
                ("name", solid("symlink")),
                ("arrow", solid("punctuation")),
                ("target", path_fill("/")),
            ],
        ),
        listing(
            "d[-rwxsStT]{9}",
            "(?P<name>.+)",
            vec![("name", solid("directory"))],
        ),
        listing(
            "-[-rw]{2}[xs][-rwxsStT]{6}",
            "(?P<name>.+)",
            vec![("name", solid("executable"))],
        ),
        listing(
            "[-dlbcps][-rwxsStT]{9}",
            "(?P<name>.+)",
            vec![("name", solid("fileName"))],
        ),
        parts(
            r"(?:^|\s)(?P<perm>[-dlbcps][-rwxsStT]{9}[.+@]?)(?:\s|$)",
            vec![("perm", PERMISSIONS)],
            false,
        ),
        parts(
            r"^(?P<user>[\w.-]+)(?P<at>@)(?P<host>[\w.-]+)(?P<colon>:)(?P<path>[~/][^\s$#]*)?\s?(?P<sigil>[$#])(?:\s|$)",
            prompt_fills(),
            false,
        ),
        parts(
            r"^\[(?P<user>[\w.-]+)(?P<at>@)(?P<host>[\w.-]+) (?P<path>[^\]]+)\](?P<sigil>[$#])(?:\s|$)",
            prompt_fills(),
            false,
        ),
        // ---- Addresses and locations ----
        parts(
            r#"\b(?P<scheme>[a-zA-Z][a-zA-Z0-9+.-]*)(?P<colon>://)(?P<host>[^\s/?#"'<>()\[\]]+)(?P<path>/[^\s?#"'<>()\[\]]*)?(?:(?P<question>\?)(?P<query>[^\s#"'<>()\[\]]*))?"#,
            vec![
                ("scheme", solid("urlScheme")),
                ("colon", solid("urlSymbol")),
                ("host", delimited("urlHost", "urlSymbol", ":")),
                ("path", delimited("urlPath", "urlSymbol", "/")),
                ("question", solid("urlSymbol")),
                ("query", QUERY),
            ],
            false,
        ),
        parts(
            r"\b(?P<name>[\w.+-]+)(?P<at>@)(?P<domain>[\w-]+(?:\.[\w-]+)+)\b",
            vec![
                ("name", solid("emailName")),
                ("at", solid("emailSymbol")),
                ("domain", delimited("emailDomain", "emailSymbol", ".")),
            ],
            false,
        ),
        parts(
            r"\b(?P<file>[\w-]+\.(?:c|h|cc|cpp|cxx|hpp|hh|rs|py|js|ts|go|java|kt|swift|m|mm|lua|sh|ino|s|S|asm|ld|v|sv))(?P<colon>:)(?P<line>\d+)\b",
            vec![
                ("file", solid("sourceFile")),
                ("colon", solid("punctuation")),
                ("line", solid("lineNumber")),
            ],
            false,
        ),
        whole(
            r#"\b[A-Za-z]:\\(?:[^\\\s"'<>|*?]+\\)*[^\\\s"'<>|*?]*"#,
            path_fill(":\\"),
            false,
        ),
        parts(
            r#"(?:^|[\s"'`(\[<=,;:])(?P<path>(?:~|\.{1,2})?(?:/[\w.@+~%-]+)+/?)"#,
            vec![("path", path_fill("/"))],
            false,
        ),
        // ---- Device vocabulary ----
        whole(
            r"\bAT(?:[+#$&%][A-Za-z0-9_]*|[A-Z][A-Z0-9]{0,4})?\b",
            solid("command"),
            false,
        ),
        whole(r"^\+[A-Z][A-Z0-9_]*:?", solid("command"), false),
        whole(
            r"\b(?:GPIO|IO|PIN|EXTI|P[A-K]|D|A)\d{1,2}\b|\b(?:UART|USART|LPUART|SPI|QSPI|I2C|I2S|TIM|TIMER|ADC|DAC|DMA|CAN|FDCAN|USB|OTG|PWM|RTC|WDT|IWDG|WWDG|SDIO|SDMMC|FMC|ETH|MAC|PHY|CORE|CPU|IRQ|NVIC|FLASH|SRAM|PSRAM|EEPROM|NVS|SPIFFS|LittleFS|FATFS)\d{0,2}\b",
            solid("peripheral"),
            false,
        ),
        whole(
            r"\b(?:CRC|CRC8|CRC16|CRC32|crc|crc8|crc16|crc32|[Cc]hecksum|CHECKSUM|chksum|cksum|LRC|FCS|MD5|md5|SHA1|SHA256|SHA-256|sha256|[Hh]ash|HASH|XOR)\b",
            solid("checksum"),
            false,
        ),
        whole(r"\bGET\b", solid("httpGet"), false),
        whole(r"\bPOST\b", solid("httpPost"), false),
        whole(r"\b(?:PUT|PATCH)\b", solid("httpPut"), false),
        whole(r"\bDELETE\b", solid("httpDelete"), false),
        whole(r"\b(?:HEAD|OPTIONS|CONNECT)\b", solid("httpOther"), false),
        parts(
            r"(?:^|\s)(?P<flag>--?[A-Za-z][\w-]*)",
            vec![("flag", solid("flag"))],
            false,
        ),
        parts(
            r"\b(?P<key>[A-Za-z_][\w.-]*)(?P<eq>=)",
            vec![("key", solid("key")), ("eq", solid("keySeparator"))],
            false,
        ),
        parts(
            r#"(?P<open>")(?P<key>[^"]+)(?P<close>")\s*(?P<colon>:)"#,
            vec![
                ("open", solid("punctuation")),
                ("key", solid("jsonKey")),
                ("close", solid("punctuation")),
                ("colon", solid("punctuation")),
            ],
            false,
        ),
        whole(
            r"\b[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+\b",
            solid("constant"),
            false,
        ),
        // ---- Log levels ----
        parts(
            r"^(?P<level>[EWIDV]) \((?P<uptime>\d+)\)(?: (?P<tag>[\w.:/-]+):)?",
            vec![
                ("level", LEVEL),
                ("uptime", solid("uptime")),
                ("tag", solid("tag")),
            ],
            false,
        ),
        parts(
            r"^(?:(?P<open>\[)(?P<uptime>\d{2}:\d{2}:\d{2}\.\d{3}(?:,\d{3})?)(?P<close>\]) )?(?P<lt><)(?P<level>err|wrn|inf|dbg)(?P<gt>>)(?: (?P<tag>[\w.:/-]+):)?",
            vec![
                ("open", solid("tagBracket")),
                ("close", solid("tagBracket")),
                ("lt", solid("tagBracket")),
                ("gt", solid("tagBracket")),
                ("uptime", delimited("uptime", "timeSeparator", ":.,")),
                ("level", LEVEL),
                ("tag", solid("tag")),
            ],
            false,
        ),
        parts(
            r"\b(?P<level>error|err|fatal|critical|crit|panic|fail|failed|failure|assert|exception|traceback|emerg|alert|warning|warn|info|notice|debug|dbg|verbose|trace)\b",
            vec![("level", LEVEL)],
            true,
        ),
        whole(
            r"\b(?:Guru Meditation Error|Backtrace|Segmentation fault|[Ss]tack overflow|Assertion failed|assert failed|[Cc]ore dump|Hard[Ff]ault|BusFault|UsageFault|MemManage|Rebooting|No such file or directory|Permission denied|command not found|Connection refused|Operation not permitted|Input/output error|Device or resource busy|not found)\b|abort\(\)",
            solid("error"),
            false,
        ),
        whole(
            r"\b(?:[Ww]atchdog|WDT|[Bb]rownout|[Rr]etry(?:ing)?|[Tt]imeout|[Tt]imed out|[Dd]isconnected|[Ll]ost|[Dd]eprecated)\b",
            solid("warning"),
            false,
        ),
        whole(
            r"\b(?:OK|SUCCESS|SUCCEEDED|PASS|PASSED|DONE|READY|CONNECTED|ONLINE|Success|Succeeded|Passed|Done|Ready|Connected|Online|success|succeeded|connected|ready|done)\b",
            solid("success"),
            false,
        ),
        whole(
            r"\b(?:true|TRUE|True|yes|YES|Yes|enabled|ENABLED|Enabled)\b",
            solid("true"),
            false,
        ),
        whole(
            r"\b(?:false|FALSE|False|null|NULL|Null|nil|NIL|None|none|NONE|NaN|undefined|nullptr|disabled|DISABLED|Disabled)\b",
            solid("null"),
            false,
        ),
        // ---- Addresses ----
        whole(
            r"\b(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}\b",
            split("macDigit", "macLetter", "macSeparator"),
            false,
        ),
        whole(
            r"\b(?:[0-9a-f]{1,4}:){7}[0-9a-f]{1,4}\b|\b(?:[0-9a-f]{1,4}:){1,6}:[0-9a-f]{1,4}(?::[0-9a-f]{1,4}){0,5}\b|::[0-9a-f]{1,4}(?::[0-9a-f]{1,4}){0,6}\b",
            IP_FILL,
            true,
        ),
        whole(r"\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{1,5})?\b", IP_FILL, false),
        whole(
            r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b",
            split("uuidDigit", "uuidLetter", "uuidSeparator"),
            true,
        ),
        pattern(
            r"\b0[xX](?P<digits>[0-9a-fA-F]+)\b",
            vec![
                ("digits", split("hexDigit", "hexLetter", "hexLetter")),
                ("", solid("hexPrefix")),
            ],
            false,
        ),
        // ---- Time ----
        parts(
            r"\b(?P<date>\d{4}[-/]\d{2}[-/]\d{2})(?:(?P<t>[T ])(?P<time>\d{2}:\d{2}(?::\d{2})?(?:[.,]\d{1,9})?)(?P<zone>Z|[+-]\d{2}:?\d{2})?)?\b",
            vec![
                ("date", date_fill("-/")),
                ("t", solid("timeSeparator")),
                ("time", TIME_FILL),
                ("zone", solid("zone")),
            ],
            false,
        ),
        parts(
            r"\b(?P<date>\d{1,2}[/.-]\d{1,2}[/.-]\d{4})\b",
            vec![("date", date_fill("/.-"))],
            false,
        ),
        whole(
            r"\b(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)[a-z]* {1,2}\d{1,2}(?:,? \d{4})?\b",
            solid("date"),
            false,
        ),
        parts(
            r"^(?P<open>\[)(?P<uptime>\s*\d+\.\d{3,6})(?P<close>\])",
            vec![
                ("open", solid("tagBracket")),
                ("uptime", solid("uptime")),
                ("close", solid("tagBracket")),
            ],
            false,
        ),
        parts(
            r"\b(?P<time>\d{1,2}:\d{2}(?::\d{2})?(?:[.,]\d{1,9})?)(?P<zone>Z|[+-]\d{2}:?\d{2}| ?(?:UTC|GMT))?\b",
            vec![("time", TIME_FILL), ("zone", solid("zone"))],
            false,
        ),
        whole(
            r"\b(?:[0-9A-Fa-f]{2} ){2,}[0-9A-Fa-f]{2}\b|\b(?:[0-9A-Fa-f]{2}[:-]){2,}[0-9A-Fa-f]{2}\b",
            split("hexByte", "hexLetter", "punctuation"),
            false,
        ),
        // ---- Processes and tags ----
        parts(
            r"\b(?P<name>[A-Za-z_][\w.-]*)(?P<open>\[)(?P<pid>\d+)(?P<close>\])",
            vec![
                ("name", solid("processName")),
                ("open", solid("processBracket")),
                ("pid", solid("processId")),
                ("close", solid("processBracket")),
            ],
            false,
        ),
        parts(
            r"(?P<open>\[)(?P<tag>[A-Za-z_][\w:./ -]{0,31}?)(?P<close>\])",
            vec![
                ("open", solid("tagBracket")),
                ("tag", solid("tag")),
                ("close", solid("tagBracket")),
            ],
            false,
        ),
        parts(
            r"^(?P<tag>[A-Za-z_][\w./-]{0,31}):(?:\s|$)",
            vec![("tag", solid("tag"))],
            false,
        ),
        // ---- Quantities ----
        parts(
            r"\b(?P<value>\d+(?:\.\d+)?)(?P<unit>ns|us|µs|μs|ms|s|sec|secs|m|min|mins|h|hr|hrs|d|days?)\b",
            vec![
                ("value", solid("duration")),
                ("unit", solid("durationUnit")),
            ],
            false,
        ),
        parts(
            r"\b(?P<value>\d+(?:\.\d+)?) ?(?P<unit>B|KB|kB|KiB|MB|MiB|GB|GiB|TB|TiB|[Bb]ytes?|kb|mb|gb|Kb|Mb)\b",
            vec![("value", solid("size")), ("unit", solid("sizeUnit"))],
            false,
        ),
        parts(
            r"(?P<value>-?\b\d+(?:\.\d+)?) ?(?P<unit>Hz|kHz|KHz|MHz|GHz|mV|uV|V|uA|mA|A|mW|W|kW|dBm|dB|°C|℃|°F|C|F|K|bps|kbps|Mbps|Gbps|baud|Ω|ohm|kΩ|mAh|Wh|mWh|lux|hPa|kPa|Pa|bar|rpm|RPM|%RH|RH|ppm|ppb|deg|rad|mm|cm|km|kg|mg)\b",
            vec![("value", solid("measure")), ("unit", solid("measureUnit"))],
            false,
        ),
        whole(r"-?\b\d+(?:\.\d+)?%", solid("percent"), false),
        whole(
            r"\b[vV]?\d+\.\d+\.\d+(?:\.\d+)?(?:[-+][\w.]+)?\b",
            solid("version"),
            false,
        ),
        // ---- Structure ----
        whole(r"-?\b\d+(?:\.\d+)?\b", solid("number"), false),
        whole(r"[{}\[\]]", solid("punctuation"), false),
        whole(r#""[^"]*""#, solid("quote"), false),
        whole(r"`[^`]+`", solid("quote"), false),
    ]
});

fn serialx_roles(text: &str) -> Vec<Option<&'static str>> {
    let mut owner: Vec<Option<&'static str>> = vec![None; text.len()];
    if text.is_empty() {
        return owner;
    }
    for pattern in PATTERNS.iter() {
        for caps in pattern.regex.captures_iter(text).flatten() {
            for (name, fill) in &pattern.fills {
                let span = if name.is_empty() {
                    caps.get(0).map(|m| (m.start(), m.end()))
                } else {
                    caps.name(name).map(|m| (m.start(), m.end()))
                };
                if let Some((start, end)) = span {
                    apply_fill(*fill, &text[start..end], start, &mut owner);
                }
            }
        }
    }
    owner
}

const MAX_RANGES_PER_LINE: usize = 240;

/// Parses one line with the serialX engine and returns role-merged byte ranges.
pub fn serialx_line(text: &str, light: bool) -> SemanticLine {
    let owner = serialx_roles(text);
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < owner.len() && ranges.len() < MAX_RANGES_PER_LINE {
        let role = owner[start];
        let mut end = start + 1;
        while end < owner.len() && owner[end] == role {
            end += 1;
        }
        if let Some(role) = role {
            let style = role_ink(role);
            let range = SemanticRange {
                start,
                end,
                color: if light { style.light } else { style.dark },
                underline: style.underlined,
                background: style
                    .ground
                    .map(|(dark_ink, light_ink)| if light { light_ink } else { dark_ink }),
            };
            ranges.push(range);
        }
        start = end;
    }
    SemanticLine { ranges, band: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coloured(text: &str) -> Vec<(String, &'static str)> {
        let owner = serialx_roles(text);
        let mut out: Vec<(String, &'static str)> = Vec::new();
        let mut previous: Option<&'static str> = None;
        for (index, ch) in text.char_indices() {
            let role = owner[index];
            if let Some(role) = role {
                if previous == Some(role)
                    && let Some(last) = out.last_mut()
                {
                    last.0.push(ch);
                } else {
                    out.push((ch.to_string(), role));
                }
            }
            previous = role;
        }
        out
    }

    fn pairs(expected: &[(&'static str, &'static str)]) -> Vec<(String, &'static str)> {
        expected
            .iter()
            .map(|(text, role)| ((*text).to_string(), *role))
            .collect()
    }

    #[test]
    fn reads_esp_idf_and_zephyr_lines() {
        assert_eq!(
            coloured("I (1234) wifi: connected to 192.168.1.20 in 350ms"),
            pairs(&[
                ("I", "info"),
                ("1234", "uptime"),
                ("wifi", "tag"),
                ("connected", "success"),
                ("192", "ipDigit"),
                (".", "ipSeparator"),
                ("168", "ipDigit"),
                (".", "ipSeparator"),
                ("1", "ipDigit"),
                (".", "ipSeparator"),
                ("20", "ipDigit"),
                ("350", "duration"),
                ("ms", "durationUnit"),
            ])
        );
        assert_eq!(coloured("E (99) main: failed")[0], ("E".into(), "error"));
        assert_eq!(coloured("W (99) x: y")[0], ("W".into(), "warning"));
        assert_eq!(coloured("D (99) x: y")[0], ("D".into(), "debug"));
        assert_eq!(coloured("V (99) x: y")[0], ("V".into(), "trace"));

        let line = coloured("[00:00:01.234,567] <wrn> bt_hci: timeout");
        assert_eq!(line[0], ("[".into(), "tagBracket"));
        assert_eq!(line[1], ("00".into(), "uptime"));
        assert_eq!(line[2], (":".into(), "timeSeparator"));
        assert!(line.contains(&("wrn".into(), "warning")));
        assert!(line.contains(&("bt_hci".into(), "tag")));
        assert!(line.contains(&("timeout".into(), "warning")));
    }

    #[test]
    fn reads_severity_words_in_any_case() {
        assert_eq!(coloured("Error: it broke")[0], ("Error".into(), "error"));
        assert_eq!(coloured("[WARN] careful")[1], ("WARN".into(), "warning"));
        assert_eq!(coloured("debug: x")[0], ("debug".into(), "debug"));
        assert_eq!(
            coloured("Guru Meditation Error: Core 0 panic'ed")[0].1,
            "error"
        );
        assert!(coloured("errors").is_empty());
    }

    #[test]
    fn splits_time_into_parts() {
        assert_eq!(
            coloured("2024-03-05T10:20:30.123Z"),
            pairs(&[
                ("2024", "date"),
                ("-", "timeSeparator"),
                ("03", "date"),
                ("-", "timeSeparator"),
                ("05", "date"),
                ("T", "timeSeparator"),
                ("10", "time"),
                (":", "timeSeparator"),
                ("20", "time"),
                (":", "timeSeparator"),
                ("30", "time"),
                (".", "timeSeparator"),
                ("123", "time"),
                ("Z", "zone"),
            ])
        );
        let at = coloured("at 10:20:30 UTC");
        assert_eq!(at[0], ("10".into(), "time"));
        assert_eq!(at.last().unwrap(), &(" UTC".into(), "zone"));
        assert_eq!(
            coloured("[    1.234567] usb 1-1")[1],
            ("    1.234567".into(), "uptime")
        );
    }

    #[test]
    fn splits_url_and_email() {
        assert_eq!(
            coloured("see https://example.com:8080/api/v1?key=abc&n=2 now"),
            pairs(&[
                ("https", "urlScheme"),
                ("://", "urlSymbol"),
                ("example.com", "urlHost"),
                (":", "urlSymbol"),
                ("8080", "urlHost"),
                ("/", "urlSymbol"),
                ("api", "urlPath"),
                ("/", "urlSymbol"),
                ("v1", "urlPath"),
                ("?", "urlSymbol"),
                ("key", "queryKey"),
                ("=", "urlSymbol"),
                ("abc", "queryValue"),
                ("&", "urlSymbol"),
                ("n", "queryKey"),
                ("=", "urlSymbol"),
                ("2", "queryValue"),
            ])
        );
        assert_eq!(
            coloured("mail ops@example.org"),
            pairs(&[
                ("ops", "emailName"),
                ("@", "emailSymbol"),
                ("example", "emailDomain"),
                (".", "emailSymbol"),
                ("org", "emailDomain"),
            ])
        );
    }

    #[test]
    fn shows_addresses_by_shape() {
        assert_eq!(
            coloured("mac aa:bb:cc:00:11:22"),
            pairs(&[
                ("aa", "macLetter"),
                (":", "macSeparator"),
                ("bb", "macLetter"),
                (":", "macSeparator"),
                ("cc", "macLetter"),
                (":", "macSeparator"),
                ("00", "macDigit"),
                (":", "macSeparator"),
                ("11", "macDigit"),
                (":", "macSeparator"),
                ("22", "macDigit"),
            ])
        );
        assert_eq!(
            coloured("at 0x3ffb1a2c"),
            pairs(&[
                ("0x", "hexPrefix"),
                ("3", "hexDigit"),
                ("ffb", "hexLetter"),
                ("1", "hexDigit"),
                ("a", "hexLetter"),
                ("2", "hexDigit"),
                ("c", "hexLetter"),
            ])
        );
        assert_eq!(coloured("fe80::1")[0], ("fe".into(), "ipLetter"));
        let uuid = coloured("id 123e4567-e89b-12d3-a456-426614174000");
        assert_eq!(uuid[0], ("123".into(), "uuidDigit"));
        assert_eq!(uuid[2], ("4567".into(), "uuidDigit"));
        assert_eq!(
            coloured("rx: DE AD BE EF"),
            pairs(&[
                ("rx", "tag"),
                ("DE", "hexLetter"),
                (" ", "punctuation"),
                ("AD", "hexLetter"),
                (" ", "punctuation"),
                ("BE", "hexLetter"),
                (" ", "punctuation"),
                ("EF", "hexLetter"),
            ])
        );
        assert!(coloured("core::fmt::write").is_empty());
    }

    #[test]
    fn keeps_words_inside_places() {
        assert_eq!(
            coloured("open /dev/tty.usbserial-1410 failed"),
            pairs(&[
                ("/", "pathSeparator"),
                ("dev", "pathSegment"),
                ("/", "pathSeparator"),
                ("tty.usbserial-1410", "pathSegment"),
                ("failed", "error"),
            ])
        );
        assert_eq!(
            coloured("assert at main.c:42"),
            pairs(&[
                ("assert", "error"),
                ("main.c", "sourceFile"),
                (":", "punctuation"),
                ("42", "lineNumber"),
            ])
        );
        assert_eq!(
            coloured("/var/log/error.log")[5],
            ("error.log".into(), "pathSegment")
        );
        assert_eq!(
            coloured("ERROR/WARN"),
            pairs(&[("ERROR", "error"), ("WARN", "warning")])
        );
    }

    #[test]
    fn paints_structure_and_quantities() {
        assert_eq!(
            coloured("count is \"value 42 here\" end"),
            pairs(&[
                ("\"value ", "quote"),
                ("42", "number"),
                (" here\"", "quote"),
            ])
        );
        assert_eq!(
            coloured("temp=25 ok=true err=null"),
            pairs(&[
                ("temp", "key"),
                ("=", "keySeparator"),
                ("25", "number"),
                ("ok", "key"),
                ("=", "keySeparator"),
                ("true", "true"),
                ("err", "key"),
                ("=", "keySeparator"),
                ("null", "null"),
            ])
        );
        assert_eq!(
            coloured("{\"rssi\": -67}"),
            pairs(&[
                ("{\"", "punctuation"),
                ("rssi", "jsonKey"),
                ("\":", "punctuation"),
                ("-67", "number"),
                ("}", "punctuation"),
            ])
        );
        assert_eq!(
            coloured("kernel[123]: [main] up"),
            pairs(&[
                ("kernel", "processName"),
                ("[", "processBracket"),
                ("123", "processId"),
                ("]", "processBracket"),
                ("[", "tagBracket"),
                ("main", "tag"),
                ("]", "tagBracket"),
            ])
        );
        assert_eq!(
            coloured("vbat 3.3V rssi -67dBm temp 25°C"),
            pairs(&[
                ("3.3", "measure"),
                ("V", "measureUnit"),
                ("-67", "measure"),
                ("dBm", "measureUnit"),
                ("25", "measure"),
                ("°C", "measureUnit"),
            ])
        );
        assert_eq!(
            coloured("free 12 KB of 4MiB, 75% used, fw v1.2.3-rc1"),
            pairs(&[
                ("12", "size"),
                ("KB", "sizeUnit"),
                ("4", "size"),
                ("MiB", "sizeUnit"),
                ("75%", "percent"),
                ("v1.2.3-rc1", "version"),
            ])
        );
        let took = coloured("took 5s");
        assert_eq!(took[0], ("5".into(), "duration"));
        assert_eq!(took[1], ("s".into(), "durationUnit"));
    }

    #[test]
    fn knows_device_words_and_listings() {
        assert_eq!(
            coloured("AT+CWJAP=\"ssid\",\"pw\"")[0],
            ("AT+CWJAP".into(), "command")
        );
        assert_eq!(coloured("+CWJAP:1")[0], ("+CWJAP:".into(), "command"));
        let devices = coloured("GPIO12 high, UART1 open");
        assert_eq!(devices[0], ("GPIO12".into(), "peripheral"));
        assert_eq!(devices[1], ("UART1".into(), "peripheral"));
        assert_eq!(coloured("CRC32 mismatch")[0], ("CRC32".into(), "checksum"));
        assert_eq!(coloured("OK"), pairs(&[("OK", "success")]));
        assert_eq!(
            coloured("GET /index.html 200")[0],
            ("GET".into(), "httpGet")
        );
        assert_eq!(coloured("DELETE /item")[0], ("DELETE".into(), "httpDelete"));
        assert_eq!(
            coloured("err=0x103 (ESP_ERR_INVALID_STATE)")[4],
            ("ESP_ERR_INVALID_STATE".into(), "constant")
        );
        assert_eq!(coloured("{\"err\": null}")[1], ("err".into(), "jsonKey"));

        assert_eq!(
            coloured("drwxr-xr-x  3 root root 4096 Aug 19 17:15 .."),
            pairs(&[
                ("d", "directory"),
                ("r", "permRead"),
                ("w", "permWrite"),
                ("x", "permExec"),
                ("r", "permRead"),
                ("-", "punctuation"),
                ("x", "permExec"),
                ("r", "permRead"),
                ("-", "punctuation"),
                ("x", "permExec"),
                ("3", "number"),
                ("root", "user"),
                ("root", "group"),
                ("4096", "size"),
                ("Aug 19", "date"),
                ("17", "time"),
                (":", "timeSeparator"),
                ("15", "time"),
                ("..", "directory"),
            ])
        );
        let file = coloured("-rw-r--r-- 1 dietpi dietpi  220 May  9 10:58 .bash_logout");
        assert_eq!(file[0], ("-".into(), "punctuation"));
        assert!(file.contains(&("dietpi".into(), "user")));
        assert!(file.contains(&("dietpi".into(), "group")));
        assert!(file.contains(&("May  9".into(), "date")));
        assert_eq!(file.last().unwrap(), &(".bash_logout".into(), "fileName"));
        assert_eq!(
            coloured("-rwxr-xr-x 1 root root 220 May  9 10:58 run.sh")
                .last()
                .unwrap(),
            &("run.sh".into(), "executable")
        );
        let link = coloured("lrwxrwxrwx 1 root root 7 Aug 19  2023 bin -> usr/bin");
        assert_eq!(link[0], ("l".into(), "symlink"));
        assert!(link.contains(&("2023".into(), "date")));
        assert!(link.contains(&("bin".into(), "symlink")));
        assert!(link.contains(&("->".into(), "punctuation")));
        assert_eq!(link.last().unwrap(), &("bin".into(), "pathSegment"));
        let device = coloured("crw-rw-rw-    1 root     root        1,   3 Aug 19 17:15 null");
        assert_eq!(device[0], ("c".into(), "special"));
        assert!(device.contains(&("1,   3".into(), "size")));
        assert_eq!(device.last().unwrap(), &("null".into(), "fileName"));
        assert_eq!(
            coloured("mode is -rw-r--r-- now")[1],
            ("r".into(), "permRead")
        );
    }

    #[test]
    fn reads_prompt_and_theme_inks() {
        assert_eq!(
            coloured("dietpi@DietPi:~$ ls -la --color=auto"),
            pairs(&[
                ("dietpi", "user"),
                ("@", "emailSymbol"),
                ("DietPi", "host"),
                (":", "punctuation"),
                ("~", "pathSegment"),
                ("$", "prompt"),
                ("-la", "flag"),
                ("--color", "flag"),
                ("=", "keySeparator"),
            ])
        );
        let prompt = coloured("[root@board ~]# cat /etc/os-release");
        assert!(prompt.contains(&("root".into(), "user")));
        assert!(prompt.contains(&("board".into(), "host")));
        assert!(prompt.contains(&("#".into(), "prompt")));
        assert_eq!(
            coloured("sh: foo: command not found").last().unwrap(),
            &("command not found".into(), "error")
        );
        assert_eq!(
            coloured("at 17:35 today"),
            pairs(&[("17", "time"), (":", "timeSeparator"), ("35", "time")])
        );
        assert_eq!(coloured("rssi -67")[0], ("-67".into(), "number"));

        let dark = serialx_line("GET https://example.com/a 200", false);
        assert_eq!(
            dark.ranges[0],
            SemanticRange {
                start: 0,
                end: 3,
                color: 0x0b0d11,
                underline: false,
                background: Some(0x5be49b),
            }
        );
        assert!(dark.ranges.iter().any(|range| {
            range.start == 12 && range.end == 23 && range.color == 0x82aaff && range.underline
        }));
        assert!(dark.band.is_none());

        let light = serialx_line("GET https://example.com/a 200", true);
        assert_eq!(light.ranges[0].color, 0xffffff);
        assert_eq!(light.ranges[0].background, Some(0x1f8a4c));
    }
}
