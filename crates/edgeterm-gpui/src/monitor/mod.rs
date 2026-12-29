//! Resource monitor: local system stats collection and panel rendering.
//!
//! The collector runs on a background timer; the UI only reads snapshots.

pub mod collector;
pub mod remote;
pub mod stats;
pub mod ui;

use std::sync::{Arc, Mutex};

pub use collector::LocalStatsCollector;
pub use stats::{MonitorHistory, MonitorSnapshot};

/// State owned by `EdgeTermApp` for the resource monitor panel.
///
/// The collector is created and refreshed on a background thread; the UI
/// thread only reads snapshots and holds a shared handle to the collector.
use std::collections::BTreeMap;

/// Which machine the resource monitor currently samples. The panel follows
/// the active session: local shells and non-SSH sessions show this machine,
/// SSH and SFTP tabs sample the host behind that session.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum MonitorTarget {
    #[default]
    Local,
    Session(String),
}

/// Which collapsible sections of the monitor panel are open.
#[derive(Clone, Copy, Debug, Default)]
pub struct MonitorExpanded {
    pub cpu_cores: bool,
    pub memory_details: bool,
    pub network_interfaces: bool,
}

#[derive(Default)]
pub struct MonitorState {
    pub target: MonitorTarget,
    pub snapshot: Option<MonitorSnapshot>,
    pub history: MonitorHistory,
    pub error: Option<String>,
    pub expanded: MonitorExpanded,
    histories: BTreeMap<MonitorTarget, MonitorHistory>,
    collector: Option<Arc<Mutex<Option<LocalStatsCollector>>>>,
}

impl MonitorState {
    /// Shared handle to the background-owned collector. The collector itself
    /// is created lazily on the background thread so no OS enumeration runs
    /// on the UI thread.
    pub fn collector_handle(&mut self) -> Arc<Mutex<Option<LocalStatsCollector>>> {
        self.collector
            .get_or_insert_with(|| Arc::new(Mutex::new(None)))
            .clone()
    }

    /// Switches the visible target, restoring whatever history that target
    /// already accumulated so tab switches do not flash a stale host.
    pub fn set_target(&mut self, target: MonitorTarget) -> bool {
        if self.target == target {
            return false;
        }
        self.target = target;
        self.history = self
            .histories
            .get(&self.target)
            .cloned()
            .unwrap_or_default();
        self.snapshot = self.history.samples().back().cloned();
        self.error = None;
        self.expanded = MonitorExpanded::default();
        true
    }

    /// Apply a freshly collected snapshot to the history of `target`. When
    /// it is the active target the visible panel updates too.
    pub fn apply_for(&mut self, target: &MonitorTarget, snapshot: MonitorSnapshot) {
        self.histories
            .entry(target.clone())
            .or_default()
            .push(snapshot.clone());
        if &self.target == target {
            self.snapshot = Some(snapshot.clone());
            self.history.push(snapshot);
            self.error = None;
        }
    }

    /// Records a collection failure for `target` when it is the active one.
    pub fn set_error(&mut self, target: &MonitorTarget, message: String) {
        if &self.target == target {
            self.error = Some(message);
        }
    }

    /// Drops the history of a closed session so it cannot linger in memory.
    pub fn forget(&mut self, target: &MonitorTarget) {
        self.histories.remove(target);
        if &self.target == target {
            self.snapshot = None;
            self.history = MonitorHistory::default();
            self.error = None;
        }
    }
}

#[cfg(test)]
mod state_tests {
    use super::*;
    use crate::monitor::stats::CpuSnapshot;

    fn snapshot(cores: u32) -> MonitorSnapshot {
        MonitorSnapshot {
            cpu: CpuSnapshot {
                cores,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn targets_keep_independent_histories() {
        let mut state = MonitorState::default();
        state.apply_for(&MonitorTarget::Local, snapshot(4));
        state.apply_for(&MonitorTarget::Session("s1".into()), snapshot(8));
        assert_eq!(state.snapshot.as_ref().unwrap().cpu.cores, 4);

        assert!(state.set_target(MonitorTarget::Session("s1".into())));
        assert_eq!(state.snapshot.as_ref().unwrap().cpu.cores, 8);
        assert_eq!(state.history.samples().len(), 1);

        state.apply_for(&MonitorTarget::Local, snapshot(6));
        assert_eq!(state.snapshot.as_ref().unwrap().cpu.cores, 8);

        assert!(state.set_target(MonitorTarget::Local));
        assert_eq!(state.history.samples().len(), 2);
        assert_eq!(state.snapshot.as_ref().unwrap().cpu.cores, 6);
    }

    #[test]
    fn setting_the_same_target_is_a_noop() {
        let mut state = MonitorState::default();
        assert!(!state.set_target(MonitorTarget::Local));
    }
}
