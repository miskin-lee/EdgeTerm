//! Resource monitor: local system stats collection and panel rendering.
//!
//! The collector runs on a background timer; the UI only reads snapshots.

pub mod collector;
pub mod stats;
pub mod ui;

use std::sync::{Arc, Mutex};

pub use collector::LocalStatsCollector;
pub use stats::{
    CpuSnapshot, DiskSnapshot, MemorySnapshot, MonitorHistory, MonitorSnapshot, NetworkSnapshot,
    SystemSnapshot,
};

/// State owned by `EdgeTermApp` for the resource monitor panel.
///
/// The collector is created and refreshed on a background thread; the UI
/// thread only reads snapshots and holds a shared handle to the collector.
#[derive(Default)]
pub struct MonitorState {
    pub snapshot: Option<MonitorSnapshot>,
    pub history: MonitorHistory,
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

    /// Apply a freshly collected snapshot to the panel state.
    pub fn apply(&mut self, snapshot: MonitorSnapshot) {
        self.snapshot = Some(snapshot.clone());
        self.history.push(snapshot);
    }
}
