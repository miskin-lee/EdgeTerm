//! Resource monitor data models.
//!
//! Pure serializable snapshots produced by [`crate::monitor::collector`].
//! The UI layer only reads these structs; it never touches `sysinfo`
//! directly, keeping the render path cheap and free of OS calls.

use std::collections::VecDeque;
use std::time::Instant;

/// How many history samples to retain. At a 2 s interval this is ~5 min.
const MAX_HISTORY: usize = 150;

#[derive(Debug, Clone, Default)]
pub struct SystemSnapshot {
    pub hostname: String,
    pub os: String,
    pub arch: String,
    pub uptime_sec: u64,
}

#[derive(Debug, Clone, Default)]
pub struct CpuSnapshot {
    pub cores: u32,
    /// Overall CPU usage in percent (0–100). `None` while warming up.
    pub usage_percent: Option<f32>,
    pub per_core: Vec<f32>,
    /// 1 / 5 / 15 minute load averages.
    pub load_avg: (f32, f32, f32),
}

impl CpuSnapshot {
    /// Usage as a 0.0–1.0 ratio (0 while warming up).
    pub fn usage_percent_ratio(&self) -> f32 {
        self.usage_percent.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0
    }
}

#[derive(Debug, Clone, Default)]
pub struct MemorySnapshot {
    pub used_mb: u64,
    pub total_mb: u64,
    pub available_mb: Option<u64>,
    pub free_mb: Option<u64>,
    pub cached_mb: Option<u64>,
    pub buffers_mb: Option<u64>,
    pub shared_mb: Option<u64>,
    pub swap_used_mb: Option<u64>,
    pub swap_total_mb: Option<u64>,
}

impl MemorySnapshot {
    /// Total the usage ratio is measured against. When the kernel reports
    /// available memory, used + available is the meaningful total (same
    /// convention as the reference implementation).
    pub fn memory_total_mb(&self) -> u64 {
        match self.available_mb {
            Some(available) => self.used_mb.saturating_add(available),
            None => self.total_mb,
        }
    }

    pub fn usage_percent(&self) -> f32 {
        let total = self.memory_total_mb();
        if total == 0 {
            return 0.0;
        }
        (self.used_mb as f32 / total as f32) * 100.0
    }
}

#[derive(Debug, Clone)]
pub struct DiskSnapshot {
    pub mount: String,
    pub used_gb: f64,
    pub total_gb: f64,
    pub available_gb: f64,
}

impl DiskSnapshot {
    pub fn usage_percent(&self) -> f32 {
        if self.total_gb <= 0.0 {
            return 0.0;
        }
        ((self.used_gb / self.total_gb) * 100.0) as f32
    }
}

#[derive(Debug, Clone)]
pub struct NetworkSnapshot {
    pub nic: String,
    /// Cumulative bytes received on this interface.
    pub rx_bytes: u64,
    /// Cumulative bytes sent on this interface.
    pub tx_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct MonitorSnapshot {
    pub system: SystemSnapshot,
    pub cpu: CpuSnapshot,
    pub memory: MemorySnapshot,
    pub disks: Vec<DiskSnapshot>,
    pub networks: Vec<NetworkSnapshot>,
    pub sampled_at: Instant,
}

impl Default for MonitorSnapshot {
    fn default() -> Self {
        Self {
            system: SystemSnapshot::default(),
            cpu: CpuSnapshot::default(),
            memory: MemorySnapshot::default(),
            disks: Vec::new(),
            networks: Vec::new(),
            sampled_at: Instant::now(),
        }
    }
}

/// Bounded sliding window of recent [`MonitorSnapshot`]s for sparklines.
///
/// A `VecDeque` capped at [`MAX_HISTORY`]; when full the oldest sample is
/// evicted. This satisfies the bounded-queue hard constraint.
#[derive(Debug, Clone, Default)]
pub struct MonitorHistory {
    samples: VecDeque<MonitorSnapshot>,
}

impl MonitorHistory {
    pub fn push(&mut self, snapshot: MonitorSnapshot) {
        if self.samples.len() >= MAX_HISTORY {
            self.samples.pop_front();
        }
        self.samples.push_back(snapshot);
    }

    pub fn samples(&self) -> &VecDeque<MonitorSnapshot> {
        &self.samples
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_caps_at_max() {
        let mut history = MonitorHistory::default();
        for i in 0..MAX_HISTORY + 20 {
            let mut snap = MonitorSnapshot::default();
            snap.cpu.cores = i as u32;
            history.push(snap);
        }
        assert_eq!(history.samples().len(), MAX_HISTORY);
        // Oldest evicted: first retained sample has cores == 20.
        assert_eq!(history.samples().front().unwrap().cpu.cores, 20);
        assert_eq!(history.samples().back().unwrap().cpu.cores, 169);
    }

    #[test]
    fn memory_usage_percent_zero_total() {
        let mem = MemorySnapshot::default();
        assert_eq!(mem.usage_percent(), 0.0);
    }

    #[test]
    fn memory_usage_percent_normal() {
        let mem = MemorySnapshot {
            used_mb: 8192,
            total_mb: 16384,
            ..Default::default()
        };
        assert!((mem.usage_percent() - 50.0).abs() < 0.01);
    }

    #[test]
    fn disk_usage_percent_zero_total() {
        let disk = DiskSnapshot {
            mount: "/".into(),
            used_gb: 100.0,
            total_gb: 0.0,
            available_gb: 0.0,
        };
        assert_eq!(disk.usage_percent(), 0.0);
    }

    #[test]
    fn cpu_warming_up_series() {
        let mut history = MonitorHistory::default();
        // First sample warming up.
        history.push(MonitorSnapshot {
            cpu: CpuSnapshot {
                usage_percent: None,
                ..Default::default()
            },
            ..Default::default()
        });
        history.push(MonitorSnapshot {
            cpu: CpuSnapshot {
                usage_percent: Some(42.0),
                ..Default::default()
            },
            ..Default::default()
        });
        let samples: Vec<Option<f32>> = history
            .samples()
            .iter()
            .map(|s| s.cpu.usage_percent)
            .collect();
        assert_eq!(samples, vec![None, Some(42.0)]);
    }

    #[test]
    fn memory_usage_uses_available_as_total_when_reported() {
        let mem = MemorySnapshot {
            used_mb: 4000,
            total_mb: 16000,
            available_mb: Some(6000),
            ..Default::default()
        };
        assert_eq!(mem.memory_total_mb(), 10_000);
        assert!((mem.usage_percent() - 40.0).abs() < 0.01);
    }
}
