//! File-list selection, type-to-select, sorting and batch collision checks
//! (`src/fileSelection.ts`, `src/fileSort.ts`).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use edgeterm_core::model::FileEntry;

use crate::state::SortKey;

/// How a press on an entry changes the selection, the way the system file
/// managers do it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectMode {
    Replace,
    Toggle,
    Range,
}

/// ⌘-click (Ctrl-click elsewhere) adds or drops one entry, Shift-click
/// selects everything from the anchor, a plain click selects just that entry.
/// `None` leaves the selection to the context menu: any button but the
/// primary one, and Control-click on macOS, which is a right click there.
pub fn click_mode(
    primary: bool,
    mac: bool,
    ctrl: bool,
    meta: bool,
    shift: bool,
) -> Option<SelectMode> {
    if !primary {
        return None;
    }
    if mac && ctrl {
        return None;
    }
    if shift {
        return Some(SelectMode::Range);
    }
    if if mac { meta } else { ctrl } {
        return Some(SelectMode::Toggle);
    }
    Some(SelectMode::Replace)
}

/// The selection after a click on `path`. `order` is the list as shown, which
/// is what a range spans; a range whose anchor is no longer listed starts
/// over from the clicked entry.
pub fn select_entry(
    selected: &mut BTreeSet<String>,
    anchor: &mut Option<String>,
    order: &[String],
    path: &str,
    mode: SelectMode,
) {
    match mode {
        SelectMode::Toggle => {
            if !selected.remove(path) {
                selected.insert(path.to_string());
            }
            *anchor = Some(path.to_string());
        }
        SelectMode::Range => {
            let from = anchor
                .as_ref()
                .and_then(|anchor| order.iter().position(|p| p == anchor));
            let to = order.iter().position(|p| p == path);
            if let (Some(from), Some(to)) = (from, to) {
                let (start, end) = if from <= to { (from, to) } else { (to, from) };
                selected.clear();
                for item in &order[start..=end] {
                    selected.insert(item.clone());
                }
                // The anchor stays where the range began.
            } else {
                selected.clear();
                selected.insert(path.to_string());
                *anchor = Some(path.to_string());
            }
        }
        SelectMode::Replace => {
            selected.clear();
            selected.insert(path.to_string());
            *anchor = Some(path.to_string());
        }
    }
}

/// A right click on `path` acts on the whole selection when the entry is part
/// of it, otherwise on that entry alone.
pub fn select_for_menu(selected: &mut BTreeSet<String>, anchor: &mut Option<String>, path: &str) {
    if !selected.contains(path) {
        selected.clear();
        selected.insert(path.to_string());
        *anchor = Some(path.to_string());
    }
}

/// A pause this long ends a type-to-select run; the next key starts afresh.
pub const TYPE_SELECT_RESET_MS: u64 = 1000;

#[derive(Debug, Clone)]
pub struct TypeRun {
    pub text: String,
    pub at: Instant,
}

/// Type-to-select: typing the start of a name selects the first entry whose
/// name starts with what was typed, ignoring case, and keys that follow within
/// `TYPE_SELECT_RESET_MS` extend it. A new run searches from the entry after
/// the selected one. Returns `None` for a key that is not typing.
#[allow(clippy::too_many_arguments)]
pub fn type_to_select(
    entries: &[FileEntry],
    anchor: Option<&str>,
    run: Option<&TypeRun>,
    key: &str,
    ctrl: bool,
    meta: bool,
    alt: bool,
    composing: bool,
    now: Instant,
) -> Option<(TypeRun, i32)> {
    if ctrl || meta || alt || composing {
        return None;
    }
    let mut chars = key.chars();
    let first = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let live = run.filter(|run| {
        now.saturating_duration_since(run.at) < Duration::from_millis(TYPE_SELECT_RESET_MS)
    });
    if key == " " && live.is_none() {
        return None;
    }
    let text = format!("{}{}", live.map(|run| run.text.as_str()).unwrap_or(""), key);
    let current = anchor
        .and_then(|anchor| entries.iter().position(|entry| entry.path == anchor))
        .map(|index| index as i32)
        .unwrap_or(-1);
    let start = if live.is_some() { current } else { current + 1 };
    let mut index = find_by_prefix(entries, &text, start);
    if index < 0 && text.chars().count() > 1 && text.chars().all(|c| c == first) {
        index = find_by_prefix(entries, &first.to_string(), current + 1);
    }
    Some((TypeRun { text, at: now }, index))
}

/// The first entry from `start` on, wrapping around, whose name starts with
/// `prefix`.
fn find_by_prefix(entries: &[FileEntry], prefix: &str, start: i32) -> i32 {
    if entries.is_empty() {
        return -1;
    }
    let wanted = prefix.to_lowercase();
    let len = entries.len() as i32;
    let from = start.rem_euclid(len);
    for offset in 0..len {
        let index = (from + offset) % len;
        if entries[index as usize]
            .name
            .to_lowercase()
            .starts_with(&wanted)
        {
            return index;
        }
    }
    -1
}

/// What copying several entries into one folder runs into.
#[derive(Debug, Clone, Default)]
pub struct BatchCollisions {
    /// Why the batch cannot start at all, or `None`.
    pub blocked: Option<String>,
    /// Items whose name is already taken by the same kind.
    pub existing: Vec<FileEntry>,
}

/// Checks a batch of `items` against the folder they are about to land in,
/// which already holds `present`, before anything is sent.
pub fn batch_collisions(
    lang: &str,
    items: &[FileEntry],
    present: &[FileEntry],
    destination_local: bool,
    fold_case: bool,
) -> BatchCollisions {
    let key = |name: &str| {
        if fold_case {
            name.to_lowercase()
        } else {
            name.to_string()
        }
    };
    let mut existing = Vec::new();
    for item in items {
        if destination_local && !is_plain_name(&item.name) {
            return BatchCollisions {
                blocked: Some(crate::i18n::translate(
                    lang,
                    "“{name}” is not a file name that can be saved here.",
                    &[("name", &item.name)],
                )),
                existing: Vec::new(),
            };
        }
        let taken = present
            .iter()
            .find(|entry| key(&entry.name) == key(&item.name));
        let Some(taken) = taken else {
            continue;
        };
        if destination_local && taken.is_symlink {
            return BatchCollisions {
                blocked: Some(crate::i18n::translate(
                    lang,
                    "Refusing to replace local symlink “{name}”.",
                    &[("name", &taken.name)],
                )),
                existing: Vec::new(),
            };
        }
        if taken.is_dir != item.is_dir {
            let key = match (destination_local, taken.is_dir) {
                (true, true) => "A local folder named “{name}” already exists.",
                (true, false) => "A local file named “{name}” already exists.",
                (false, true) => "A remote folder named “{name}” already exists.",
                (false, false) => "A remote file named “{name}” already exists.",
            };
            return BatchCollisions {
                blocked: Some(crate::i18n::translate(
                    lang,
                    key,
                    &[("name", &taken.name)],
                )),
                existing: Vec::new(),
            };
        }
        existing.push(item.clone());
    }
    BatchCollisions {
        blocked: None,
        existing,
    }
}

/// How many names `replace_prompt` lists before summing up the rest.
const PROMPT_NAMES: usize = 5;

/// The question asked before a batch replaces or merges into `existing`, and
/// the label of the button that goes ahead.
pub fn replace_prompt(
    lang: &str,
    existing: &[FileEntry],
    destination_local: bool,
) -> (String, String) {
    let ok_label = if existing.iter().all(|item| item.is_dir) {
        crate::i18n::t(lang, "Merge").to_string()
    } else {
        crate::i18n::t(lang, "Replace").to_string()
    };
    let location = if destination_local {
        crate::i18n::t(lang, "Local")
    } else {
        crate::i18n::t(lang, "Remote")
    };
    if existing.len() == 1 {
        let item = &existing[0];
        let message = if item.is_dir {
            crate::i18n::translate(
                lang,
                "Merge into {location} folder “{}”? Existing files with the same names will be replaced.",
                &[("location", location)],
            )
            .replacen("{}", &item.name, 1)
        } else {
            crate::i18n::translate(
                lang,
                "Replace {location} file “{}”?",
                &[("location", location)],
            )
            .replacen("{}", &item.name, 1)
        };
        return (message, ok_label);
    }
    let mut names: Vec<String> = existing
        .iter()
        .take(PROMPT_NAMES)
        .map(|item| format!("“{}”", item.name))
        .collect();
    if existing.len() > PROMPT_NAMES {
        names.push(crate::i18n::translate(
            lang,
            "… and {count} more",
            &[("count", &(existing.len() - PROMPT_NAMES).to_string())],
        ));
    }
    let key = if destination_local {
        "{count} items already exist in the local folder: {names}."
    } else {
        "{count} items already exist in the remote folder: {names}."
    };
    let message = format!(
        "{}\n\n{}",
        crate::i18n::translate(
            lang,
            key,
            &[
                ("count", &existing.len().to_string()),
                ("names", &names.join(", ")),
            ],
        ),
        crate::i18n::t(
            lang,
            "Files with the same names will be replaced and folders merged."
        ),
    );
    (message, ok_label)
}

/// The footer name for item `index` of `count`: just the name when it is alone.
pub fn batch_item_name(name: &str, index: usize, count: usize) -> String {
    if count > 1 {
        format!("{name} ({}/{count})", index + 1)
    } else {
        name.to_string()
    }
}

pub fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['\\', '/', '\0'])
}

/// Natural, case-insensitive name comparison approximating
/// `Intl.Collator(undefined, { numeric: true, sensitivity: "base" })`.
pub fn compare_names(a: &str, b: &str) -> std::cmp::Ordering {
    let mut left = a.chars().peekable();
    let mut right = b.chars().peekable();
    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(l), Some(r)) => {
                if l.is_ascii_digit() && r.is_ascii_digit() {
                    let lnum = take_number(&mut left);
                    let rnum = take_number(&mut right);
                    let lval = lnum.trim_start_matches('0');
                    let rval = rnum.trim_start_matches('0');
                    let order = lval
                        .len()
                        .cmp(&rval.len())
                        .then_with(|| lval.cmp(rval))
                        .then_with(|| lnum.len().cmp(&rnum.len()));
                    if order != std::cmp::Ordering::Equal {
                        return order;
                    }
                } else {
                    let lc = l.to_lowercase().next().unwrap_or(l);
                    let rc = r.to_lowercase().next().unwrap_or(r);
                    if lc != rc {
                        return lc.cmp(&rc);
                    }
                    left.next();
                    right.next();
                }
            }
        }
    }
}

fn take_number(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut out = String::new();
    while let Some(c) = chars.peek().copied() {
        if !c.is_ascii_digit() {
            break;
        }
        out.push(c);
        chars.next();
    }
    out
}

/// Newest / largest first for metadata; names start at A.
pub fn default_direction(key: SortKey) -> bool {
    key == SortKey::Name
}

/// Sorts entries for display: folders first in either direction, missing
/// metadata last within its group, ties by natural name.
pub fn sort_entries(entries: &[FileEntry], key: SortKey, ascending: bool) -> Vec<&FileEntry> {
    let mut out: Vec<&FileEntry> = entries.iter().collect();
    let direction = if ascending { 1 } else { -1 };
    out.sort_by(|a, b| {
        if a.is_dir != b.is_dir {
            return if a.is_dir {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            };
        }
        if key == SortKey::Name {
            return compare_names(&a.name, &b.name).mul(direction);
        }
        let value = |entry: &FileEntry| -> Option<i64> {
            match key {
                SortKey::Modified => entry.modified,
                SortKey::Size if entry.is_dir || entry.is_symlink => None,
                SortKey::Size => Some(entry.size as i64),
                SortKey::Name => None,
            }
        };
        match (value(a), value(b)) {
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(_), None) => std::cmp::Ordering::Less,
            (Some(av), Some(bv)) => {
                let order = av.cmp(&bv).mul(direction);
                if order == std::cmp::Ordering::Equal {
                    compare_names(&a.name, &b.name)
                } else {
                    order
                }
            }
            (None, None) => compare_names(&a.name, &b.name),
        }
    });
    out
}

trait MulOrder {
    fn mul(self, direction: i32) -> Self;
}

impl MulOrder for std::cmp::Ordering {
    fn mul(self, direction: i32) -> Self {
        if direction >= 0 { self } else { self.reverse() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, is_dir: bool, size: u64) -> FileEntry {
        FileEntry {
            name: name.into(),
            path: format!("/{name}"),
            is_dir,
            is_symlink: false,
            size,
            modified: None,
            permissions: None,
            owner: None,
            group: None,
        }
    }

    #[test]
    fn click_modes_follow_platform_conventions() {
        assert_eq!(
            click_mode(true, true, false, false, false),
            Some(SelectMode::Replace)
        );
        assert_eq!(click_mode(true, true, true, false, false), None);
        assert_eq!(
            click_mode(true, true, false, true, false),
            Some(SelectMode::Toggle)
        );
        assert_eq!(
            click_mode(true, false, true, false, false),
            Some(SelectMode::Toggle)
        );
        assert_eq!(
            click_mode(true, false, false, false, true),
            Some(SelectMode::Range)
        );
        assert_eq!(click_mode(false, false, false, false, false), None);
    }

    #[test]
    fn range_selection_spans_the_shown_order() {
        let order: Vec<String> = ["/a", "/b", "/c", "/d"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut selected = BTreeSet::new();
        let mut anchor = Some("/b".to_string());
        select_entry(&mut selected, &mut anchor, &order, "/d", SelectMode::Range);
        assert_eq!(
            selected.iter().cloned().collect::<Vec<_>>(),
            vec!["/b", "/c", "/d"]
        );
        assert_eq!(anchor.as_deref(), Some("/b"));
    }

    #[test]
    fn type_to_select_steps_and_repeats() {
        let entries = vec![
            entry("alpha", false, 0),
            entry("beta", false, 0),
            entry("ssh", false, 0),
            entry("sync", false, 0),
        ];
        let now = Instant::now();
        let (run, index) =
            type_to_select(&entries, None, None, "s", false, false, false, false, now).unwrap();
        assert_eq!(index, 2);
        let (run, index) = type_to_select(
            &entries,
            Some("/ssh"),
            Some(&run),
            "s",
            false,
            false,
            false,
            false,
            now + Duration::from_millis(100),
        )
        .unwrap();
        assert_eq!(run.text, "ss");
        // The live run keeps its entry while that still matches.
        assert_eq!(index, 2);
        // A pause starts a fresh run from the entry after the anchor.
        let (run, index) = type_to_select(
            &entries,
            Some("/ssh"),
            Some(&TypeRun {
                text: "s".into(),
                at: now,
            }),
            "s",
            false,
            false,
            false,
            false,
            now + Duration::from_millis(1500),
        )
        .unwrap();
        assert_eq!(run.text, "s");
        assert_eq!(index, 3);
        let (_, index) = type_to_select(
            &entries,
            Some("/sync"),
            None,
            "a",
            false,
            false,
            false,
            false,
            now + Duration::from_millis(1500),
        )
        .unwrap();
        assert_eq!(index, 0);
    }

    #[test]
    fn batch_collisions_block_kind_mismatch_and_collect_same_kind() {
        let present = vec![entry("a.txt", false, 1), entry("dir", true, 0)];
        let items = vec![entry("a.txt", false, 9)];
        let result = batch_collisions("en", &items, &present, true, false);
        assert!(result.blocked.is_none());
        assert_eq!(result.existing.len(), 1);
        let mismatch = batch_collisions("en", &[entry("dir", false, 1)], &present, true, false);
        assert!(mismatch.blocked.unwrap().contains("local folder"));
        let blocked = batch_collisions("en", &[entry("../x", false, 1)], &present, true, false);
        assert!(blocked.blocked.is_some());
    }

    #[test]
    fn sorting_keeps_folders_first_and_names_natural() {
        let entries = vec![
            entry("file10", false, 1),
            entry("file2", false, 1),
            entry("zeta", true, 0),
            entry("alpha", true, 0),
        ];
        let sorted = sort_entries(&entries, SortKey::Name, true);
        let names: Vec<&str> = sorted.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["alpha", "zeta", "file2", "file10"]);
    }

    #[test]
    fn replace_prompt_labels_merge_for_folders() {
        let (message, label) = replace_prompt("en", &[entry("d", true, 0)], true);
        assert_eq!(label, "Merge");
        assert!(message.contains("Local folder"));
        let (_, label) = replace_prompt("en", &[entry("f", false, 1)], false);
        assert_eq!(label, "Replace");
    }
}
