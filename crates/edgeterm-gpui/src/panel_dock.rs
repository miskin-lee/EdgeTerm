//! Panel docking slots, ported from `src/panelDock.ts`.
//!
//! Each tool panel sits in exactly one dock (`left` / `right` / `bottom`),
//! whether it is visible or not, so hiding a panel and showing it again puts
//! it back in the same place. Panels can be moved between docks and their
//! order within a dock is significant (top-to-bottom in side docks,
//! left-to-right in the bottom dock).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Smallest usable panel size inside a shared dock while dragging its splitter.
pub const MIN_PANEL_PX: f32 = 72.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PanelName {
    Sessions,
    Filer,
    Sender,
    Monitor,
}

impl PanelName {
    pub const ALL: [PanelName; 4] = [
        PanelName::Sessions,
        PanelName::Filer,
        PanelName::Sender,
        PanelName::Monitor,
    ];

    pub fn key(self) -> &'static str {
        match self {
            PanelName::Sessions => "sessions",
            PanelName::Filer => "filer",
            PanelName::Sender => "sender",
            PanelName::Monitor => "monitor",
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        match value {
            "sessions" => Some(PanelName::Sessions),
            "filer" => Some(PanelName::Filer),
            "sender" => Some(PanelName::Sender),
            "monitor" => Some(PanelName::Monitor),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PanelName::Sessions => "Session",
            PanelName::Filer => "Filer",
            PanelName::Sender => "Sender",
            PanelName::Monitor => "Monitor",
        }
    }

    pub fn default_dock(self) -> DockSlot {
        match self {
            PanelName::Sessions => DockSlot::Left,
            PanelName::Filer => DockSlot::Right,
            PanelName::Sender => DockSlot::Bottom,
            PanelName::Monitor => DockSlot::Bottom,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockSlot {
    Left,
    Right,
    Bottom,
}

impl DockSlot {
    pub const ALL: [DockSlot; 3] = [DockSlot::Left, DockSlot::Right, DockSlot::Bottom];

    pub fn label(self) -> &'static str {
        match self {
            DockSlot::Left => "Left",
            DockSlot::Right => "Right",
            DockSlot::Bottom => "Bottom",
        }
    }

    pub fn is_side(self) -> bool {
        matches!(self, DockSlot::Left | DockSlot::Right)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelDocks {
    pub left: Vec<PanelName>,
    pub right: Vec<PanelName>,
    pub bottom: Vec<PanelName>,
}

impl Default for PanelDocks {
    fn default() -> Self {
        Self {
            left: vec![PanelName::Sessions],
            right: vec![PanelName::Filer],
            bottom: vec![PanelName::Sender, PanelName::Monitor],
        }
    }
}

impl PanelDocks {
    pub fn list(&self, dock: DockSlot) -> &[PanelName] {
        match dock {
            DockSlot::Left => &self.left,
            DockSlot::Right => &self.right,
            DockSlot::Bottom => &self.bottom,
        }
    }

    fn list_mut(&mut self, dock: DockSlot) -> &mut Vec<PanelName> {
        match dock {
            DockSlot::Left => &mut self.left,
            DockSlot::Right => &mut self.right,
            DockSlot::Bottom => &mut self.bottom,
        }
    }

    pub fn dock_of(&self, panel: PanelName) -> DockSlot {
        DockSlot::ALL
            .into_iter()
            .find(|dock| self.list(*dock).contains(&panel))
            .unwrap_or_else(|| panel.default_dock())
    }

    /// Moves `panel` into `dock`, in front of `before` (or last when `before`
    /// is `None`, absent from that dock, or the panel itself).
    pub fn move_panel(
        &mut self,
        panel: PanelName,
        dock: DockSlot,
        before: Option<PanelName>,
    ) -> bool {
        let before = before.filter(|name| *name != panel);
        for slot in DockSlot::ALL {
            self.list_mut(slot).retain(|name| *name != panel);
        }
        let target = self.list_mut(dock);
        let index = before.and_then(|name| target.iter().position(|n| *n == name));
        match index {
            Some(index) => target.insert(index, panel),
            None => target.push(panel),
        }
        true
    }

    /// Drop unknown names and duplicates, and put any unplaced panel back in
    /// its default dock, so every panel appears exactly once.
    pub fn normalize(&mut self) {
        let mut seen = BTreeSet::new();
        for dock in DockSlot::ALL {
            let list = self.list_mut(dock);
            list.retain(|panel| seen.insert(*panel));
        }
        for panel in PanelName::ALL {
            if !seen.contains(&panel) {
                self.list_mut(panel.default_dock()).push(panel);
            }
        }
    }

    /// Builds a normalized layout from raw strings, ignoring unknown names.
    pub fn from_parts(left: Vec<String>, right: Vec<String>, bottom: Vec<String>) -> Self {
        let mut docks = Self {
            left: parse_names(left),
            right: parse_names(right),
            bottom: parse_names(bottom),
        };
        docks.normalize();
        docks
    }

    pub fn from_value(value: &Value) -> Self {
        let list = |key: &str| -> Vec<String> {
            value
                .get(key)
                .and_then(|v| v.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default()
        };
        Self::from_parts(list("left"), list("right"), list("bottom"))
    }
}

fn parse_names(values: Vec<String>) -> Vec<PanelName> {
    values
        .into_iter()
        .filter_map(|name| PanelName::from_key(&name))
        .collect()
}

impl Serialize for PanelDocks {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        #[derive(Serialize)]
        struct Raw<'a> {
            left: Vec<&'a str>,
            right: Vec<&'a str>,
            bottom: Vec<&'a str>,
        }
        let raw = Raw {
            left: self.left.iter().map(|panel| panel.key()).collect(),
            right: self.right.iter().map(|panel| panel.key()).collect(),
            bottom: self.bottom.iter().map(|panel| panel.key()).collect(),
        };
        raw.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for PanelDocks {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        Ok(PanelDocks::from_value(&value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_places_each_panel_once() {
        let docks = PanelDocks::default();
        assert_eq!(docks.left, vec![PanelName::Sessions]);
        assert_eq!(docks.right, vec![PanelName::Filer]);
        assert_eq!(docks.bottom, vec![PanelName::Sender, PanelName::Monitor]);
        assert_eq!(docks.dock_of(PanelName::Filer), DockSlot::Right);
        assert_eq!(docks.dock_of(PanelName::Monitor), DockSlot::Bottom);
    }

    #[test]
    fn move_panel_keeps_single_placement_and_order() {
        let mut docks = PanelDocks::default();
        docks.move_panel(PanelName::Sender, DockSlot::Left, None);
        assert_eq!(docks.left, vec![PanelName::Sessions, PanelName::Sender]);
        assert_eq!(docks.bottom, vec![PanelName::Monitor]);
        docks.move_panel(PanelName::Sender, DockSlot::Left, Some(PanelName::Sessions));
        assert_eq!(docks.left, vec![PanelName::Sender, PanelName::Sessions]);
        assert_eq!(
            docks
                .left
                .iter()
                .filter(|p| **p == PanelName::Sender)
                .count(),
            1
        );
    }

    #[test]
    fn parse_drops_unknown_duplicates_and_fills_missing() {
        let value = serde_json::json!({
            "left": ["filer", "bogus", "filer"],
            "right": [],
            "bottom": ["sender"]
        });
        let docks = PanelDocks::from_value(&value);
        // Sessions was missing from the stored value and returned to its
        // default dock, after the panels the file did place.
        assert_eq!(docks.dock_of(PanelName::Sessions), DockSlot::Left);
        assert_eq!(docks.left, vec![PanelName::Filer, PanelName::Sessions]);
        assert_eq!(docks.right, Vec::<PanelName>::new());
        assert_eq!(docks.bottom, vec![PanelName::Sender, PanelName::Monitor]);
    }

    #[test]
    fn serde_roundtrip() {
        let mut docks = PanelDocks::default();
        docks.move_panel(
            PanelName::Sessions,
            DockSlot::Bottom,
            Some(PanelName::Sender),
        );
        let text = serde_json::to_string(&docks).unwrap();
        let parsed: PanelDocks = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed, docks);
    }
}
