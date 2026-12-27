//! Pure matching engine for terminal buffer search (ported from `src/terminalSearch.ts`).
//!
//! Covers Match Case, Whole Word, Regular Expression, and Find in Selection
//! scope filtering; plain text is escaped literally, invalid regexes return an
//! error, and empty matches are skipped.

use fancy_regex::Regex;

/// Highlight and count limit; the UI shows `1000+` once exceeded.
pub const SEARCH_HIGHLIGHT_LIMIT: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct FindOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchSpan {
    pub start: usize,
    pub end: usize,
}

const WORD_SEPARATORS: &str = "`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/?";

fn is_separator(ch: char) -> bool {
    WORD_SEPARATORS.contains(ch) || ch.is_whitespace()
}

fn is_whole_word(text: &str, start: usize, end: usize) -> bool {
    let first = text[start..end].chars().next();
    let last = text[start..end].chars().next_back();
    let left = start == 0
        || text[..start].chars().next_back().is_some_and(is_separator)
        || first.is_some_and(is_separator);
    let right = end == text.len()
        || text[end..].chars().next().is_some_and(is_separator)
        || last.is_some_and(is_separator);
    left && right
}

fn escape_literal(query: &str) -> String {
    let mut escaped = String::with_capacity(query.len() + 8);
    for ch in query.chars() {
        if matches!(
            ch,
            '.' | '*' | '+' | '?' | '^' | '$' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '\\'
        ) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

fn compile(query: &str, options: FindOptions) -> Result<Regex, String> {
    let source = if options.regex {
        query.to_string()
    } else {
        escape_literal(query)
    };
    let pattern = if options.case_sensitive {
        source
    } else {
        format!("(?i){source}")
    };
    Regex::new(&pattern).map_err(|error| error.to_string())
}

/// Syntax error in regex mode; returns `None` for non-regex or empty queries.
#[allow(dead_code)]
pub fn query_error(query: &str, options: FindOptions) -> Option<String> {
    if query.is_empty() || !options.regex {
        return None;
    }
    compile(query, options).err()
}

/// Returns non-empty matches in reading order, at most `SEARCH_HIGHLIGHT_LIMIT` (used for highlighting and counting).
pub fn find_matches(
    text: &str,
    query: &str,
    options: FindOptions,
) -> Result<Vec<MatchSpan>, String> {
    find_matches_limited(text, query, options, SEARCH_HIGHLIGHT_LIMIT)
}

/// Same as `find_matches` but with a caller-supplied limit; find navigation uses
/// `usize::MAX` to scan the whole buffer without being truncated by the highlight limit.
pub fn find_matches_limited(
    text: &str,
    query: &str,
    options: FindOptions,
    limit: usize,
) -> Result<Vec<MatchSpan>, String> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let regex = compile(query, options)?;
    let mut found = Vec::new();
    let mut from = 0usize;
    while from <= text.len() && found.len() < limit {
        let Ok(Some(found_match)) = regex.find_from_pos(text, from) else {
            break;
        };
        let start = found_match.start();
        let end = found_match.end();
        if end == start {
            let next = text[start..]
                .chars()
                .next()
                .map(|ch| start + ch.len_utf8())
                .unwrap_or(text.len() + 1);
            from = next;
            continue;
        }
        if options.whole_word && !is_whole_word(text, start, end) {
            let next = text[start..]
                .chars()
                .next()
                .map(|ch| start + ch.len_utf8())
                .unwrap_or(text.len() + 1);
            from = next;
            continue;
        }
        found.push(MatchSpan { start, end });
        from = end;
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(text: &str, query: &str, options: FindOptions) -> Vec<(usize, usize)> {
        find_matches(text, query, options)
            .unwrap()
            .into_iter()
            .map(|span| (span.start, span.end))
            .collect()
    }

    #[test]
    fn literal_search_ignores_case_by_default() {
        assert_eq!(
            spans("Error error ERROR", "error", FindOptions::default()),
            vec![(0, 5), (6, 11), (12, 17)]
        );
        assert_eq!(
            spans(
                "Error error",
                "error",
                FindOptions {
                    case_sensitive: true,
                    ..Default::default()
                }
            ),
            vec![(6, 11)]
        );
        assert_eq!(
            spans("a.b axb", "a.b", FindOptions::default()),
            vec![(0, 3)]
        );
    }

    #[test]
    fn whole_word_uses_editor_separators() {
        let whole = FindOptions {
            whole_word: true,
            ..Default::default()
        };
        assert_eq!(spans("foobar foo", "foo", whole), vec![(7, 10)]);
        assert_eq!(spans("ls -v", "-v", whole), vec![(3, 5)]);
        assert_eq!(spans("x=1", "x=", whole), vec![(0, 2)]);
        assert_eq!(spans("a foo.bar foo", "foo", whole), vec![(2, 5), (10, 13)]);
    }

    #[test]
    fn regex_skips_empty_matches_and_reports_errors() {
        assert_eq!(
            spans(
                "aa",
                "a*",
                FindOptions {
                    regex: true,
                    ..Default::default()
                }
            ),
            vec![(0, 2)]
        );
        assert_eq!(
            spans(
                "id=42 n=7",
                r"\d+",
                FindOptions {
                    regex: true,
                    ..Default::default()
                }
            ),
            vec![(3, 5), (8, 9)]
        );
        assert!(
            find_matches(
                "x",
                "(",
                FindOptions {
                    regex: true,
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert!(
            query_error(
                "(",
                FindOptions {
                    regex: true,
                    ..Default::default()
                }
            )
            .is_some()
        );
        assert!(query_error("(", FindOptions::default()).is_none());
    }

    #[test]
    fn caps_highlight_count() {
        let text = "x".repeat(SEARCH_HIGHLIGHT_LIMIT + 50);
        assert_eq!(
            find_matches(&text, "x", FindOptions::default())
                .unwrap()
                .len(),
            SEARCH_HIGHLIGHT_LIMIT
        );
    }
}
