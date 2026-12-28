//! Prompt vocabulary shared by terminal activity tracking and semantic
//! coloring (`src/semanticColors.ts` prompt matchers + `src/terminalPrompt.ts`).

use std::sync::LazyLock;

use regex::Regex;

/// Tokens that make up a shell prompt: `user@host:cwd$`, `[user@host cwd]$`,
/// `user@host cwd %` and the like.
static USER_PROMPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\[?([A-Za-z0-9._-]+)@([A-Za-z0-9._-]+)(?::|\s+)([^\]$#>%❯]*?)\]?\s*([$#>%❯])")
        .expect("valid user prompt regex")
});

/// Prompts without a `user@host`: `$ ls`, `sh-4.2$ ls`, `~ % ls`, `❯ ls`, `>>>`.
static BARE_PROMPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([A-Za-z~/][\w.~/-]*\s?)?(>>>|[$#%>❯➜])").expect("valid bare prompt regex")
});

/// cmd.exe and PowerShell prompts: `C:\Users\x>dir`, `PS C:\Users\x> ls`.
static WINDOWS_PROMPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(PS)\s?([A-Za-z]:\\[^<>|]*?|[/~][^<>|]*?)?|([A-Za-z]:\\[^<>|]*?))>")
        .expect("valid windows prompt regex")
});

/// A REPL in the middle of a statement, asking for its next line.
static CONTINUATION_PROMPTS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // SQL*Plus and SQLcl number the lines of a statement (`  2  `); RMAN `2> `.
        r"^\s*\d+>?\s+$",
        // Python, node and mongosh `... `, sqlite `   ...> `, beeline `. . . .> `.
        r"^\s*(?:\.\s?){3,}>?\s$",
        // MySQL and MariaDB `    -> `, `    '> `, `   /*> `; Hive `    > `.
        r"^\s*(?:->|['`]>|/\*>|>)\s$",
        // psql, whose prompt marks what is open: `postgres=# `, `postgres-# `,
        // `postgres(# `, `app=> `, `app=*# ` inside a transaction.
        r#"^[\w.-]+[=\-*'"$(^!][*!?]?[#>]\s$"#,
    ]
    .into_iter()
    .map(|pattern| Regex::new(pattern).expect("valid continuation prompt regex"))
    .collect()
});

/// Network device CLIs, whose prompt names the view a configuration command
/// just entered. Names with spaces are not matched.
static DEVICE_PROMPTS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // Huawei and H3C user view `<HUAWEI>`.
        r"^<[^<>\s]+>\s?$",
        // Their system view and sub-views `[HUAWEI]`, `[~HUAWEI]`.
        r"^\[[~*]?[^\[\]\s]+\]\s?$",
        // Cisco, Ruijie and ZTE `Switch>`, `Router(config-if)#`; Junos `user@router# `.
        r"^[\w.@-]+(?:\([^()]+\))?[#>]\s?$",
    ]
    .into_iter()
    .map(|pattern| Regex::new(pattern).expect("valid device prompt regex"))
    .collect()
});

/// End byte offset of a shell prompt at the start of `text`, or `None` when
/// the line does not look like a prompt.
pub fn shell_prompt_end(text: &str) -> Option<usize> {
    if let Some(m) = WINDOWS_PROMPT.find(text) {
        return Some(m.end());
    }
    if let Some(m) = USER_PROMPT.find(text) {
        // The JS regex has a look-ahead: the sign must be followed by
        // whitespace or the end of the line.
        if followed_by_ws_or_end(text, m.end()) {
            return Some(m.end());
        }
    }
    let caps = BARE_PROMPT.captures(text)?;
    let end = caps.get(0)?.end();
    if !followed_by_ws(text, end) {
        return None;
    }
    // A bare `#` is a comment, not a root prompt, so the sign needs a prefix.
    let has_prefix = caps.get(1).is_some();
    let sign = caps.get(2).map(|m| m.as_str()).unwrap_or("");
    if has_prefix || sign != "#" {
        Some(end)
    } else {
        None
    }
}

fn followed_by_ws_or_end(text: &str, end: usize) -> bool {
    match text[end..].chars().next() {
        None => true,
        Some(c) => c.is_whitespace(),
    }
}

fn followed_by_ws(text: &str, end: usize) -> bool {
    text[end..]
        .chars()
        .next()
        .is_some_and(|c| c.is_whitespace())
}

/// True when the line contains a prompt alone, with no submitted command.
pub fn is_shell_prompt(text: &str) -> bool {
    match shell_prompt_end(text) {
        Some(end) => text[end..].trim().is_empty(),
        None => false,
    }
}

/// True when `text`, a line up to the cursor, holds a prompt alone: a shell
/// prompt, a REPL's continuation prompt or a network device prompt.
pub fn is_input_prompt(text: &str) -> bool {
    // Appending a space lets a compact bare prompt such as `$` satisfy the
    // same look-ahead rule as `$ command` in semantic coloring.
    if is_shell_prompt(&format!("{text} ")) {
        return true;
    }
    CONTINUATION_PROMPTS
        .iter()
        .chain(DEVICE_PROMPTS.iter())
        .any(|regex| regex.is_match(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_shell_prompts_and_their_end() {
        for (line, end) in [
            ("user@host:/tmp$ ", "user@host:/tmp$"),
            ("[user@host ~]$ ", "[user@host ~]$"),
            ("user@host cwd % ", "user@host cwd %"),
            ("C:\\Users\\x>", "C:\\Users\\x>"),
            ("PS C:\\Users\\x> ", "PS C:\\Users\\x>"),
            ("$ ", "$"),
            ("❯ ", "❯"),
        ] {
            assert_eq!(shell_prompt_end(line), Some(end.len()), "line: {line:?}");
            assert!(is_shell_prompt(line), "expected prompt: {line:?}");
        }
    }

    #[test]
    fn rejects_commands_and_comments() {
        assert_eq!(shell_prompt_end("# a comment"), None);
        assert!(!is_shell_prompt("$ ls"));
        assert!(!is_shell_prompt("just some output"));
    }

    #[test]
    fn accepts_repl_and_device_prompts() {
        for line in [
            "  2  ",
            "... ",
            "    -> ",
            "postgres=# ",
            "<HUAWEI>",
            "[HUAWEI-GigabitEthernet0/0/1]",
            "Router(config-if)#",
            "user@router# ",
        ] {
            assert!(is_input_prompt(line), "expected input prompt: {line:?}");
        }
        assert!(!is_input_prompt("plain output"));
    }
}
