//! Configurable keyboard shortcuts, ported from `src/shortcuts.ts`.

use std::collections::BTreeMap;

use gpui::Modifiers;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyChord {
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub meta: bool,
    pub code: String,
}

impl KeyChord {
    pub fn new(code: &str, ctrl: bool, alt: bool, shift: bool, meta: bool) -> Self {
        Self {
            ctrl,
            alt,
            shift,
            meta,
            code: code.to_string(),
        }
    }

    pub fn label(&self) -> String {
        #[cfg(target_os = "macos")]
        {
            let mut out = String::new();
            if self.ctrl {
                out.push('⌃');
            }
            if self.alt {
                out.push('⌥');
            }
            if self.shift {
                out.push('⇧');
            }
            if self.meta {
                out.push('⌘');
            }
            out.push_str(&key_label(&self.code));
            return out;
        }
        #[cfg(not(target_os = "macos"))]
        {
            let mut parts = Vec::new();
            if self.ctrl {
                parts.push("Ctrl".to_string());
            }
            if self.alt {
                parts.push("Alt".to_string());
            }
            if self.shift {
                parts.push("Shift".to_string());
            }
            if self.meta {
                parts.push(if cfg!(target_os = "windows") {
                    "Win".to_string()
                } else {
                    "Super".to_string()
                });
            }
            parts.push(key_label(&self.code));
            parts.join("+")
        }
    }

    pub fn matches(&self, code: &str, mods: &Modifiers) -> bool {
        self.ctrl == mods.control
            && self.alt == mods.alt
            && self.shift == mods.shift
            && self.meta == mods.platform
            && self.code == code
    }
}

pub fn key_label(code: &str) -> String {
    match code {
        "ArrowLeft" => "←".into(),
        "ArrowRight" => "→".into(),
        "ArrowUp" => "↑".into(),
        "ArrowDown" => "↓".into(),
        "BracketLeft" => "[".into(),
        "BracketRight" => "]".into(),
        "Backslash" => "\\".into(),
        "Semicolon" => ";".into(),
        "Quote" => "'".into(),
        "Comma" => ",".into(),
        "Period" => ".".into(),
        "Slash" => "/".into(),
        "Minus" => "-".into(),
        "Equal" => "=".into(),
        "Backquote" => "`".into(),
        "Space" => "Space".into(),
        "Enter" => "Enter".into(),
        "Tab" => "Tab".into(),
        "Backspace" => "Backspace".into(),
        "Delete" => "Del".into(),
        "Escape" => "Esc".into(),
        "PageUp" => "PgUp".into(),
        "PageDown" => "PgDn".into(),
        "Insert" => "Ins".into(),
        "IntlBackslash" => "\\".into(),
        _ => {
            if let Some(letter) = code.strip_prefix("Key") {
                letter.to_string()
            } else if let Some(digit) = code.strip_prefix("Digit") {
                digit.to_string()
            } else if let Some(rest) = code.strip_prefix("Numpad") {
                format!("Num {}", key_label(rest))
            } else {
                code.into()
            }
        }
    }
}

/// Converts a GPUI keystroke key into the physical-key style code used by
/// the original shortcut table (`KeyN`, `BracketLeft`, `ArrowLeft`, …).
pub fn code_from_key(key: &str) -> Option<String> {
    if key.is_empty() {
        return None;
    }
    let lower = key.to_ascii_lowercase();
    if lower.len() == 1 {
        let ch = lower.chars().next().unwrap();
        if ch.is_ascii_alphabetic() {
            return Some(format!("Key{}", ch.to_ascii_uppercase()));
        }
        if ch.is_ascii_digit() {
            return Some(format!("Digit{ch}"));
        }
    }
    let mapped = match lower.as_str() {
        "[" | "{" => "BracketLeft",
        "]" | "}" => "BracketRight",
        "\\" | "|" => "Backslash",
        ";" | ":" => "Semicolon",
        "'" | "\"" => "Quote",
        "," | "<" => "Comma",
        "." | ">" => "Period",
        "/" | "?" => "Slash",
        "-" | "_" => "Minus",
        "=" | "+" => "Equal",
        "`" | "~" => "Backquote",
        "space" => "Space",
        "enter" | "return" => "Enter",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "delete" | "del" => "Delete",
        "escape" | "esc" => "Escape",
        "left" | "arrowleft" => "ArrowLeft",
        "right" | "arrowright" => "ArrowRight",
        "up" | "arrowup" => "ArrowUp",
        "down" | "arrowdown" => "ArrowDown",
        "home" => "Home",
        "end" => "End",
        "pageup" | "page_up" => "PageUp",
        "pagedown" | "page_down" => "PageDown",
        "insert" | "ins" => "Insert",
        "f1" => "F1",
        "f2" => "F2",
        "f3" => "F3",
        "f4" => "F4",
        "f5" => "F5",
        "f6" => "F6",
        "f7" => "F7",
        "f8" => "F8",
        "f9" => "F9",
        "f10" => "F10",
        "f11" => "F11",
        "f12" => "F12",
        "f13" => "F13",
        "f14" => "F14",
        "f15" => "F15",
        "f16" => "F16",
        "f17" => "F17",
        "f18" => "F18",
        "f19" => "F19",
        "f20" => "F20",
        _ => return None,
    };
    Some(mapped.to_string())
}

impl KeyChord {
    /// Whether `key` (the typed character GPUI reports) matches this chord's
    /// physical code. Letters and digits accept the character as a fallback
    /// so a non-QWERTY layout still triggers the shortcut printed on the key.
    pub fn matches_key(&self, key: &str, code: &str, mods: &Modifiers) -> bool {
        if self.matches(code, mods) {
            return true;
        }
        if self.ctrl == mods.control
            && self.alt == mods.alt
            && self.shift == mods.shift
            && self.meta == mods.platform
        {
            if let Some(letter) = self.code.strip_prefix("Key") {
                return key.eq_ignore_ascii_case(letter);
            }
            if let Some(digit) = self.code.strip_prefix("Digit") {
                return key == digit;
            }
        }
        false
    }
}

fn is_shift_only_key(code: &str) -> bool {
    matches!(
        code,
        "Insert" | "Delete" | "Home" | "End" | "PageUp" | "PageDown"
    ) || code
        .strip_prefix('F')
        .and_then(|n| n.parse::<u32>().ok())
        .map(|n| (1..=24).contains(&n))
        .unwrap_or(false)
}

fn tab_digit_modifiers(ctrl: bool, alt: bool, shift: bool, meta: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        meta && !ctrl && !alt && !shift
    }
    #[cfg(not(target_os = "macos"))]
    {
        alt && !ctrl && !meta && !shift
    }
}

/// Why `binding` cannot be given to a command, or `None` when it can.
/// Ported from `chordProblem` in `src/shortcuts.ts`.
pub fn chord_problem(lang: &str, binding: &KeyChord) -> Option<String> {
    let bare_shift = binding.shift && is_shift_only_key(&binding.code);
    if !binding.ctrl && !binding.alt && !binding.meta && !bare_shift {
        let key = if cfg!(target_os = "macos") {
            "Hold ⌘, ⌥ or ⌃ as well, or the key would be typed into the terminal."
        } else {
            "Hold Ctrl or Alt as well, or the key would be typed into the terminal."
        };
        return Some(crate::i18n::t(lang, key).to_string());
    }
    #[cfg(target_os = "macos")]
    {
        let reserved = [
            (KeyChord::new("KeyX", false, false, false, true), "Cut"),
            (
                KeyChord::new("KeyQ", false, false, false, true),
                "Quit EdgeTerm",
            ),
            (
                KeyChord::new("KeyH", false, false, false, true),
                "Hide EdgeTerm",
            ),
            (KeyChord::new("KeyM", false, false, false, true), "Minimize"),
        ];
        if let Some((_, owner)) = reserved.iter().find(|(chord, _)| chord == binding) {
            let chord_label = binding.label();
            let owner_label = crate::i18n::t(lang, *owner);
            return Some(crate::i18n::translate(
                lang,
                "{chord} is already {owner}.",
                &[("chord", chord_label.as_str()), ("owner", owner_label)],
            ));
        }
    }
    if let Some(digit) = binding
        .code
        .strip_prefix("Digit")
        .filter(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit() && *d != "0")
        && tab_digit_modifiers(binding.ctrl, binding.alt, binding.shift, binding.meta)
    {
        let chord_label = binding.label();
        return Some(crate::i18n::translate(
            lang,
            "{chord} switches to tab {digit}.",
            &[("chord", chord_label.as_str()), ("digit", digit)],
        ));
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppShortcut {
    NewSession,
    CloseSession,
    Find,
    FindNext,
    Clear,
    RevealCwd,
    PrevTab,
    NextTab,
    SplitRight,
    SplitDown,
    PrevPane,
    NextPane,
    Copy,
    Paste,
    SelectAll,
    PanelSessions,
    PanelFiler,
    PanelSender,
    PanelMonitor,
    Tab(usize),
}

pub struct ShortcutCommand {
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub action: AppShortcut,
}

pub const COMMANDS: &[ShortcutCommand] = &[
    ShortcutCommand {
        id: "newSession",
        label: "New Session",
        hint: "Open the new-session dialog",
        action: AppShortcut::NewSession,
    },
    ShortcutCommand {
        id: "closeSession",
        label: "Close Session",
        hint: "Close the current tab",
        action: AppShortcut::CloseSession,
    },
    ShortcutCommand {
        id: "prevTab",
        label: "Previous Session",
        hint: "Select the tab on the left",
        action: AppShortcut::PrevTab,
    },
    ShortcutCommand {
        id: "nextTab",
        label: "Next Session",
        hint: "Select the tab on the right",
        action: AppShortcut::NextTab,
    },
    ShortcutCommand {
        id: "splitRight",
        label: "Split Right",
        hint: "Open the current session's profile again in a pane to the right",
        action: AppShortcut::SplitRight,
    },
    ShortcutCommand {
        id: "splitDown",
        label: "Split Down",
        hint: "Open the current session's profile again in a pane below",
        action: AppShortcut::SplitDown,
    },
    ShortcutCommand {
        id: "prevPane",
        label: "Previous Pane",
        hint: "Focus the pane before this one",
        action: AppShortcut::PrevPane,
    },
    ShortcutCommand {
        id: "nextPane",
        label: "Next Pane",
        hint: "Focus the pane after this one",
        action: AppShortcut::NextPane,
    },
    ShortcutCommand {
        id: "copy",
        label: "Copy",
        hint: "Copy the terminal selection",
        action: AppShortcut::Copy,
    },
    ShortcutCommand {
        id: "paste",
        label: "Paste",
        hint: "Paste the clipboard into the terminal",
        action: AppShortcut::Paste,
    },
    ShortcutCommand {
        id: "selectAll",
        label: "Select All",
        hint: "Select the whole terminal buffer",
        action: AppShortcut::SelectAll,
    },
    ShortcutCommand {
        id: "find",
        label: "Find",
        hint: "Search the terminal buffer",
        action: AppShortcut::Find,
    },
    ShortcutCommand {
        id: "findNext",
        label: "Find Next",
        hint: "Jump to the next match",
        action: AppShortcut::FindNext,
    },
    ShortcutCommand {
        id: "clear",
        label: "Clear Buffer",
        hint: "Clear the screen and scrollback",
        action: AppShortcut::Clear,
    },
    ShortcutCommand {
        id: "revealCwd",
        label: "Reveal Working Directory",
        hint: "Point the Filer at the shell's directory",
        action: AppShortcut::RevealCwd,
    },
    ShortcutCommand {
        id: "panelSessions",
        label: "Toggle Session Panel",
        hint: "Show or hide the left panel",
        action: AppShortcut::PanelSessions,
    },
    ShortcutCommand {
        id: "panelFiler",
        label: "Toggle Filer Panel",
        hint: "Show or hide the right panel",
        action: AppShortcut::PanelFiler,
    },
    ShortcutCommand {
        id: "panelSender",
        label: "Toggle Sender Panel",
        hint: "Show or hide the bottom panel",
        action: AppShortcut::PanelSender,
    },
    ShortcutCommand {
        id: "panelMonitor",
        label: "Toggle Monitor Panel",
        hint: "Show or hide the resource monitor panel",
        action: AppShortcut::PanelMonitor,
    },
];

#[derive(Debug, Clone)]
pub struct ShortcutTable {
    pub bindings: BTreeMap<String, Option<KeyChord>>,
}

impl Default for ShortcutTable {
    fn default() -> Self {
        Self::defaults()
    }
}

impl Serialize for ShortcutTable {
    /// Only bindings that differ from the platform defaults are written, so
    /// a later release may change an untouched default without being pinned
    /// by an old saved file.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let defaults = Self::defaults();
        let mut overrides: BTreeMap<&str, Option<KeyChord>> = BTreeMap::new();
        for cmd in COMMANDS {
            let current = self.bindings.get(cmd.id).cloned().unwrap_or(None);
            let default = defaults.bindings.get(cmd.id).cloned().unwrap_or(None);
            if current != default {
                overrides.insert(cmd.id, current);
            }
        }
        overrides.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ShortcutTable {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = BTreeMap::<String, serde_json::Value>::deserialize(deserializer)?;
        let mut table = Self::defaults();
        for (key, value) in raw {
            if !COMMANDS.iter().any(|cmd| cmd.id == key) {
                continue;
            }
            if value.is_null() {
                table.bindings.insert(key, None);
                continue;
            }
            if let Some(chord) = parse_chord(&value) {
                table.bindings.insert(key, Some(chord));
            }
            // Malformed entries are skipped, leaving the default in place.
        }
        Ok(table)
    }
}

fn parse_chord(value: &serde_json::Value) -> Option<KeyChord> {
    let object = value.as_object()?;
    let code = object.get("code")?.as_str()?;
    if code.is_empty() {
        return None;
    }
    let flag = |name: &str| object.get(name).and_then(|v| v.as_bool());
    Some(KeyChord {
        ctrl: flag("ctrl")?,
        alt: flag("alt")?,
        shift: flag("shift")?,
        meta: flag("meta")?,
        code: code.chars().take(40).collect(),
    })
}

impl ShortcutTable {
    pub fn defaults() -> Self {
        let mut b = BTreeMap::new();
        #[cfg(target_os = "macos")]
        {
            b.insert(
                "newSession".into(),
                Some(KeyChord::new("KeyN", false, false, false, true)),
            );
            b.insert(
                "closeSession".into(),
                Some(KeyChord::new("KeyW", false, false, false, true)),
            );
            b.insert(
                "find".into(),
                Some(KeyChord::new("KeyF", false, false, false, true)),
            );
            b.insert(
                "findNext".into(),
                Some(KeyChord::new("KeyG", false, false, false, true)),
            );
            b.insert(
                "clear".into(),
                Some(KeyChord::new("KeyK", false, false, false, true)),
            );
            b.insert(
                "revealCwd".into(),
                Some(KeyChord::new("KeyJ", false, false, false, true)),
            );
            b.insert(
                "prevTab".into(),
                Some(KeyChord::new("BracketLeft", false, false, false, true)),
            );
            b.insert(
                "nextTab".into(),
                Some(KeyChord::new("BracketRight", false, false, false, true)),
            );
            b.insert(
                "splitRight".into(),
                Some(KeyChord::new("Backslash", false, false, false, true)),
            );
            b.insert(
                "splitDown".into(),
                Some(KeyChord::new("Backslash", false, false, true, true)),
            );
            b.insert(
                "prevPane".into(),
                Some(KeyChord::new("BracketLeft", false, true, false, true)),
            );
            b.insert(
                "nextPane".into(),
                Some(KeyChord::new("BracketRight", false, true, false, true)),
            );
            b.insert(
                "copy".into(),
                Some(KeyChord::new("KeyC", false, false, false, true)),
            );
            b.insert(
                "paste".into(),
                Some(KeyChord::new("KeyV", false, false, false, true)),
            );
            b.insert(
                "selectAll".into(),
                Some(KeyChord::new("KeyA", false, false, false, true)),
            );
            b.insert(
                "panelSessions".into(),
                Some(KeyChord::new("ArrowLeft", false, true, false, true)),
            );
            b.insert(
                "panelFiler".into(),
                Some(KeyChord::new("ArrowRight", false, true, false, true)),
            );
            b.insert(
                "panelSender".into(),
                Some(KeyChord::new("ArrowDown", false, true, false, true)),
            );
            b.insert(
                "panelMonitor".into(),
                Some(KeyChord::new("ArrowUp", false, true, false, true)),
            );
        }
        #[cfg(not(target_os = "macos"))]
        {
            b.insert(
                "newSession".into(),
                Some(KeyChord::new("KeyN", false, true, false, false)),
            );
            b.insert(
                "closeSession".into(),
                Some(KeyChord::new("KeyW", true, false, true, false)),
            );
            b.insert(
                "find".into(),
                Some(KeyChord::new("KeyF", true, false, true, false)),
            );
            b.insert(
                "findNext".into(),
                Some(KeyChord::new("KeyG", true, false, true, false)),
            );
            b.insert(
                "clear".into(),
                Some(KeyChord::new("KeyK", false, true, false, false)),
            );
            b.insert(
                "revealCwd".into(),
                Some(KeyChord::new("KeyJ", true, false, true, false)),
            );
            b.insert(
                "prevTab".into(),
                Some(KeyChord::new("BracketLeft", false, true, false, false)),
            );
            b.insert(
                "nextTab".into(),
                Some(KeyChord::new("BracketRight", false, true, false, false)),
            );
            b.insert(
                "splitRight".into(),
                Some(KeyChord::new("Backslash", true, false, true, false)),
            );
            b.insert(
                "splitDown".into(),
                Some(KeyChord::new("Backslash", true, true, false, false)),
            );
            b.insert(
                "prevPane".into(),
                Some(KeyChord::new("BracketLeft", true, true, false, false)),
            );
            b.insert(
                "nextPane".into(),
                Some(KeyChord::new("BracketRight", true, true, false, false)),
            );
            b.insert(
                "copy".into(),
                Some(KeyChord::new("KeyC", true, false, true, false)),
            );
            b.insert(
                "paste".into(),
                Some(KeyChord::new("KeyV", true, false, true, false)),
            );
            b.insert(
                "selectAll".into(),
                Some(KeyChord::new("KeyA", true, false, true, false)),
            );
            b.insert(
                "panelSessions".into(),
                Some(KeyChord::new("ArrowLeft", true, true, false, false)),
            );
            b.insert(
                "panelFiler".into(),
                Some(KeyChord::new("ArrowRight", true, true, false, false)),
            );
            b.insert(
                "panelSender".into(),
                Some(KeyChord::new("ArrowDown", true, true, false, false)),
            );
            b.insert(
                "panelMonitor".into(),
                Some(KeyChord::new("ArrowUp", true, true, false, false)),
            );
        }
        Self { bindings: b }
    }

    pub fn chord(&self, id: &str) -> Option<&KeyChord> {
        self.bindings.get(id).and_then(|c| c.as_ref())
    }

    pub fn label(&self, id: &str) -> String {
        self.chord(id).map(|c| c.label()).unwrap_or_default()
    }

    /// Resolve an incoming key press to an app shortcut, or `None` when the
    /// key must go to the focused widget/terminal.
    pub fn match_shortcut(&self, key: &str, mods: &Modifiers) -> Option<AppShortcut> {
        let code = code_from_key(key)?;
        // Tab digits: Alt+1..9 (Cmd+1..9 on macOS), fixed.
        let digit = code
            .strip_prefix("Digit")
            .and_then(|d| d.parse::<usize>().ok())
            .or_else(|| {
                if key.len() == 1 {
                    key.parse::<usize>().ok()
                } else {
                    None
                }
            });
        if let Some(n) = digit
            && (1..=9).contains(&n)
            && tab_digit_modifiers(mods.control, mods.alt, mods.shift, mods.platform)
        {
            return Some(AppShortcut::Tab(n));
        }
        for cmd in COMMANDS {
            if let Some(chord) = self.chord(cmd.id)
                && chord.matches_key(key, &code, mods)
            {
                return Some(cmd.action);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_table_has_all_commands() {
        let table = ShortcutTable::default();
        for cmd in COMMANDS {
            assert!(
                table.chord(cmd.id).is_some(),
                "missing default for {}",
                cmd.id
            );
        }
    }

    #[test]
    fn serialization_stores_only_overrides() {
        let mut table = ShortcutTable::defaults();
        let json = serde_json::to_value(&table).unwrap();
        assert!(json.as_object().unwrap().is_empty());

        table.bindings.insert(
            "clear".into(),
            Some(KeyChord::new("F5", false, false, true, false)),
        );
        table.bindings.insert("find".into(), None);
        let json = serde_json::to_value(&table).unwrap();
        let object = json.as_object().unwrap();
        assert_eq!(object.len(), 2);
        assert_eq!(object["clear"]["code"], "F5");
        assert!(object["find"].is_null());

        let round: ShortcutTable = serde_json::from_value(json).unwrap();
        assert_eq!(round.chord("clear").unwrap().code, "F5");
        assert!(round.chord("find").is_none());
        // Untouched commands follow defaults.
        assert_eq!(
            round.chord("newSession"),
            ShortcutTable::defaults().chord("newSession")
        );
    }

    #[test]
    fn malformed_and_unknown_entries_are_ignored() {
        let value = serde_json::json!({
            "newSession": {"code": "KeyN", "ctrl": true, "alt": false, "shift": false, "meta": false},
            "find": {"code": "KeyF"},
            "bogus": {"code": "KeyB", "ctrl": true, "alt": false, "shift": false, "meta": false}
        });
        let table: ShortcutTable = serde_json::from_value(value).unwrap();
        assert_eq!(table.chord("newSession").unwrap().code, "KeyN");
        // Malformed `find` falls back to its default.
        assert_eq!(table.chord("find"), ShortcutTable::defaults().chord("find"));
        assert!(table.chord("bogus").is_none());
    }

    #[test]
    fn validation_matches_upstream_rules() {
        let bare = KeyChord::new("KeyA", false, false, false, false);
        assert!(chord_problem("en", &bare).is_some());

        // Shift alone is enough for navigation keys.
        let shift_insert = KeyChord::new("Insert", false, false, true, false);
        assert!(chord_problem("en", &shift_insert).is_none());
        let shift_letter = KeyChord::new("KeyA", false, false, true, false);
        assert!(chord_problem("en", &shift_letter).is_some());

        #[cfg(not(target_os = "macos"))]
        {
            let alt_digit = KeyChord::new("Digit3", false, true, false, false);
            assert!(chord_problem("en", &alt_digit).unwrap().contains("tab 3"));
            let ctrl_alt_digit = KeyChord::new("Digit3", true, true, false, false);
            assert!(chord_problem("en", &ctrl_alt_digit).is_none());
        }
    }

    #[test]
    fn chord_matches_typed_character_for_letters() {
        let chord = KeyChord::new("KeyN", false, true, false, false);
        let mods = Modifiers {
            alt: true,
            ..Default::default()
        };
        assert!(chord.matches_key("n", "KeyN", &mods));
        // Typed character fallback (layout remap).
        assert!(chord.matches_key("n", "SomeOtherKey", &mods));
    }
}
