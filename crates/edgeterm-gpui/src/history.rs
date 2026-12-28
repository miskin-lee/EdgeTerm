//! In-memory mirror of the persisted command history and the IDE-style
//! completion candidates it produces (`src/history.ts`).

use edgeterm_core::model::CommandHistoryEntry;

pub const MAX_ENTRIES: usize = 5000;
pub const MAX_SUGGESTIONS: usize = 8;
/// A candidate must add at least this many characters beyond the input.
pub const MIN_GAIN: usize = 3;
/// Typed characters (whitespace excluded) before suggestions appear.
pub const MIN_INPUT: usize = 2;

const PREFIX_BONUS: i64 = 4_000_000_000_000_000;
const HOST_BONUS: i64 = 2_000_000_000_000_000;

/// One row of the completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSuggestion {
    pub command: String,
    /// Where the typed input occurs in the command, for highlighting.
    pub match_start: usize,
}

/// In-memory mirror of the persisted command history, shared by every
/// terminal. Suggestion lookup is IDE-style: once `MIN_INPUT` characters are
/// typed, every entry containing the typed input and extending it by at
/// least `MIN_GAIN` characters is a candidate, ranked prefix-first,
/// same-host-first, most-recent-first.
#[derive(Default)]
pub struct CommandHistory {
    entries: Vec<CommandHistoryEntry>,
}

impl CommandHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load(&mut self, entries: Vec<CommandHistoryEntry>) {
        self.entries = entries;
    }

    #[cfg(test)]
    pub fn entries(&self) -> &[CommandHistoryEntry] {
        &self.entries
    }

    /// Records a command run on `host`, returning true when the in-memory
    /// mirror changed. Persistence is the caller's job.
    pub fn record(&mut self, command: &str, host: &str, now_ms: i64) -> bool {
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|entry| entry.command == command && entry.host == host)
        {
            existing.count = existing.count.saturating_add(1);
            existing.last_used = now_ms;
            return true;
        }
        self.entries.push(CommandHistoryEntry {
            command: command.to_string(),
            host: host.to_string(),
            count: 1,
            last_used: now_ms,
        });
        if self.entries.len() > MAX_ENTRIES {
            let oldest = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(index, _)| index)
                .unwrap_or(0);
            self.entries.remove(oldest);
        }
        true
    }

    pub fn suggest(&self, input: &str, host: &str) -> Vec<CommandSuggestion> {
        if input.trim().chars().count() < MIN_INPUT {
            return Vec::new();
        }
        let input_len = input.chars().count();
        // The same command may be remembered for several hosts; keep only the
        // best-scoring occurrence of each command text.
        let mut best: std::collections::HashMap<&str, (i64, usize)> =
            std::collections::HashMap::new();
        for entry in &self.entries {
            if entry.command.chars().count() < input_len + MIN_GAIN {
                continue;
            }
            let Some(byte_index) = entry.command.find(input) else {
                continue;
            };
            let match_start = entry.command[..byte_index].chars().count();
            let score = (if match_start == 0 { PREFIX_BONUS } else { 0 })
                + (if entry.host == host { HOST_BONUS } else { 0 })
                + entry.last_used;
            match best.get(entry.command.as_str()) {
                Some((seen, _)) if *seen >= score => {}
                _ => {
                    best.insert(entry.command.as_str(), (score, match_start));
                }
            }
        }
        let mut ranked: Vec<(&str, i64, usize)> = best
            .into_iter()
            .map(|(command, (score, match_start))| (command, score, match_start))
            .collect();
        ranked.sort_by_key(|item| std::cmp::Reverse(item.1));
        ranked.truncate(MAX_SUGGESTIONS);
        ranked
            .into_iter()
            .map(|(command, _, match_start)| CommandSuggestion {
                command: command.to_string(),
                match_start,
            })
            .collect()
    }

    /// Forgets `command` on every host. Returns true when anything was removed.
    pub fn remove(&mut self, command: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.command != command);
        self.entries.len() != before
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(command: &str, host: &str, last_used: i64) -> CommandHistoryEntry {
        CommandHistoryEntry {
            command: command.into(),
            host: host.into(),
            count: 1,
            last_used,
        }
    }

    #[test]
    fn suggestions_require_two_typed_characters_and_three_extra_chars() {
        let mut history = CommandHistory::new();
        history.record("git status", "h1", 100);
        assert!(history.suggest("g", "h1").is_empty());
        assert_eq!(history.suggest("gi", "h1").len(), 1);
        history.record("git", "h1", 200);
        assert!(
            history
                .suggest("git", "h1")
                .iter()
                .all(|s| s.command != "git")
        );
    }

    #[test]
    fn ranks_prefix_and_same_host_first_then_recency() {
        let mut history = CommandHistory::new();
        history.record("git status", "h1", 100);
        history.record("echo git", "h1", 900);
        history.record("git log", "h2", 500);
        let out = history.suggest("git", "h1");
        assert_eq!(
            out.iter().map(|s| s.command.as_str()).collect::<Vec<_>>(),
            vec!["git status", "git log", "echo git"]
        );
        assert_eq!(out[2].match_start, 5);
    }

    #[test]
    fn deduplicates_same_command_across_hosts_keeping_best_score() {
        let mut history = CommandHistory::new();
        history.load(vec![
            entry("git status", "other", 10),
            entry("git status", "h1", 20),
        ]);
        let out = history.suggest("git", "h1");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].command, "git status");
    }

    #[test]
    fn ignores_short_gain_and_removes_entries() {
        let mut history = CommandHistory::new();
        history.record("cd .", "h1", 10);
        assert!(history.suggest("cd", "h1").is_empty());
        history.record("git status", "h1", 10);
        assert!(history.remove("git status"));
        assert!(!history.remove("git status"));
    }

    #[test]
    fn caps_entries_at_the_maximum() {
        let mut history = CommandHistory::new();
        for i in 0..(MAX_ENTRIES as i64 + 5) {
            history.record(&format!("cmd {i}"), "h1", i);
        }
        assert_eq!(history.entries().len(), MAX_ENTRIES);
        assert!(history.entries().iter().all(|e| e.last_used >= 5));
    }
}
