//! Recognizes the agentic CLIs — Claude Code, Codex, Gemini CLI and the like —
//! that hold the terminal for a whole session (`src/aiTools.ts`).

/// Binary names, as they are typed. Basenames, so a full path also matches.
const AI_CLIS: &[&str] = &[
    "claude",
    "codex",
    "gemini",
    "aider",
    "cursor-agent",
    "copilot",
    "amp",
    "opencode",
    "crush",
    "goose",
    "qwen",
    "droid",
    "openhands",
    "grok",
    "claude-code",
    "gemini-cli",
];

/// Words that only stand in front of the real command.
const PREFIXES: &[&str] = &[
    "sudo", "doas", "env", "command", "exec", "time", "nohup", "npx", "pnpx", "bunx", "uvx",
];

/// Flags that turn these tools into a one-shot run with no session to follow.
const ONE_SHOT_FLAGS: &[&str] = &[
    "-p",
    "--print",
    "--prompt",
    "-m",
    "--message",
    "-h",
    "--help",
    "-v",
    "-V",
    "--version",
];

/// First-argument subcommands that do not open a session.
const ONE_SHOT_SUBCOMMANDS: &[&str] = &[
    "exec",
    "run",
    "mcp",
    "update",
    "upgrade",
    "install",
    "uninstall",
    "doctor",
    "config",
    "login",
    "logout",
    "auth",
    "help",
    "version",
    "completion",
    "setup-token",
    "migrate-installer",
];

fn runner_second_words(name: &str) -> &'static [&'static str] {
    match name {
        "npm" => &["exec"],
        "pnpm" => &["dlx", "exec"],
        "yarn" => &["dlx"],
        "bun" => &["x"],
        "uv" => &["run"],
        "deno" => &["run"],
        _ => &[],
    }
}

/// Last path segment, without a Windows executable suffix, lower-cased.
fn binary_name(token: &str) -> String {
    let base = token.rsplit(['/', '\\']).next().unwrap_or("");
    let lower = base.to_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".ps1"] {
        if let Some(stripped) = lower.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    lower
}

fn is_assignment(token: &str) -> bool {
    let Some(eq) = token.find('=') else {
        return false;
    };
    let name = &token[..eq];
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {
            chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        _ => false,
    }
}

/// True when the command line starts an interactive session with one of the
/// agentic CLIs. `cd repo && claude` counts; a pipeline does not, since a
/// tool reading from a pipe is not driving the terminal.
pub fn is_ai_session_command(command: &str) -> bool {
    command
        .split("&&")
        .flat_map(|part| part.split("||"))
        .flat_map(|part| part.split(';'))
        .filter(|segment| !segment.contains('|'))
        .any(starts_ai_session)
}

fn starts_ai_session(segment: &str) -> bool {
    let tokens: Vec<&str> = segment
        .split_whitespace()
        .filter(|t| !t.is_empty())
        .collect();
    let mut index = 0;
    let mut prefixed = false;
    while index < tokens.len() {
        let token = tokens[index];
        // `sudo -E claude`, `npx -y ...`: options belong to the prefix in front.
        if is_assignment(token) || (prefixed && token.starts_with('-')) {
            index += 1;
            continue;
        }
        let name = binary_name(token);
        if PREFIXES.contains(&name.as_str()) {
            index += 1;
            prefixed = true;
            continue;
        }
        if index + 1 < tokens.len() && runner_second_words(&name).contains(&tokens[index + 1]) {
            index += 2;
            prefixed = true;
            continue;
        }
        break;
    }

    let Some(binary) = tokens.get(index) else {
        return false;
    };
    if !AI_CLIS.contains(&binary_name(binary).as_str()) {
        return false;
    }

    let args = &tokens[index + 1..];
    if args.iter().any(|arg| ONE_SHOT_FLAGS.contains(arg)) {
        return false;
    }
    // Only the first positional word is a subcommand; a quoted opening prompt
    // (`codex "run the tests"`) keeps its quote and never looks like one.
    let first = args.iter().find(|arg| !arg.starts_with('-'));
    match first {
        None => true,
        Some(first) => !ONE_SHOT_SUBCOMMANDS.contains(first),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_interactive_agent_cli_commands() {
        for command in [
            "claude",
            "codex",
            "codex --model gpt-5",
            "claude --resume",
            "claude \"fix the failing test\"",
            "gemini",
            "aider",
            "cursor-agent",
            "/usr/local/bin/claude",
            "~/.claude/local/claude",
            "./codex",
            "claude.cmd",
            "ANTHROPIC_API_KEY=x claude",
            "sudo -E claude",
            "npx @anthropic-ai/claude-code",
            "pnpm dlx opencode",
            "cd ~/work/repo && claude",
        ] {
            assert!(is_ai_session_command(command), "expected AI: {command}");
        }
    }

    #[test]
    fn rejects_one_shot_and_non_agent_commands() {
        for command in [
            "",
            "ls -la",
            "top",
            "git commit -m claude",
            "vim claude.ts",
            "claude -p 'summarise this'",
            "claude --print hello",
            "codex exec 'run the tests'",
            "claude mcp list",
            "claude --version",
            "cat notes.md | claude",
            "npx create-react-app claude",
        ] {
            assert!(
                !is_ai_session_command(command),
                "expected non-AI: {command}"
            );
        }
    }
}
