//! Background resource collector built on `sysinfo`.
//!
//! The collector is stateful: CPU usage and network rates are deltas between
//! two refreshes, so the first snapshot reports a warming-up CPU exactly
//! like a freshly connected host. Call [`LocalStatsCollector::refresh`] on a
//! 2 s timer; the caller decides whether the Monitor panel is visible.

use super::stats::{
    CpuSnapshot, DiskSnapshot, MemorySnapshot, MonitorSnapshot, NetworkSnapshot, SystemSnapshot,
};
use sysinfo::{Disks, Networks, RefreshKind, System};

/// Minimum interval between CPU refreshes (sysinfo's recommended value).
const MIN_CPU_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

pub struct LocalStatsCollector {
    system: System,
    networks: Networks,
    disks: Disks,
    last_refresh: Option<std::time::Instant>,
}

impl Default for LocalStatsCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalStatsCollector {
    pub fn new() -> Self {
        let system = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(sysinfo::CpuRefreshKind::nothing().with_cpu_usage())
                .with_memory(sysinfo::MemoryRefreshKind::everything()),
        );
        Self {
            system,
            networks: Networks::new_with_refreshed_list(),
            disks: Disks::new_with_refreshed_list(),
            last_refresh: None,
        }
    }

    /// Refresh all subsystems and produce a snapshot.
    pub fn refresh(&mut self) -> MonitorSnapshot {
        let now = std::time::Instant::now();
        let warmed = self
            .last_refresh
            .map(|prev| now.duration_since(prev) >= MIN_CPU_INTERVAL)
            .unwrap_or(false);

        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.networks.refresh(true);
        self.disks.refresh(true);

        self.last_refresh = Some(now);

        let cpu = self.collect_cpu(warmed);
        let memory = self.collect_memory();
        let disks = self.collect_disks();
        let networks = self.collect_networks();
        let system = self.collect_system();

        MonitorSnapshot {
            system,
            cpu,
            memory,
            disks,
            networks,
            sampled_at: now,
        }
    }

    fn collect_cpu(&self, warmed: bool) -> CpuSnapshot {
        let cpus = self.system.cpus();
        let overall = if warmed {
            Some(self.system.global_cpu_usage().clamp(0.0, 100.0))
        } else {
            None
        };
        let per_core = cpus
            .iter()
            .map(|c| c.cpu_usage().clamp(0.0, 100.0))
            .collect();
        let load = System::load_average();
        CpuSnapshot {
            cores: cpus.len() as u32,
            usage_percent: overall,
            per_core,
            load_avg: (load.one as f32, load.five as f32, load.fifteen as f32),
        }
    }

    fn collect_memory(&self) -> MemorySnapshot {
        let mem = &self.system;
        let mut snapshot = MemorySnapshot {
            used_mb: mem.used_memory() / 1024 / 1024,
            total_mb: mem.total_memory() / 1024 / 1024,
            available_mb: Some(mem.available_memory() / 1024 / 1024),
            free_mb: Some(mem.free_memory() / 1024 / 1024),
            swap_used_mb: Some(mem.used_swap() / 1024 / 1024),
            swap_total_mb: Some(mem.total_swap() / 1024 / 1024),
            ..Default::default()
        };
        #[cfg(target_os = "linux")]
        {
            let details = linux_memory_details();
            snapshot.cached_mb = details.cached_mb;
            snapshot.buffers_mb = details.buffers_mb;
            snapshot.shared_mb = details.shared_mb;
        }
        snapshot
    }

    fn collect_disks(&self) -> Vec<DiskSnapshot> {
        self.disks
            .iter()
            .map(|disk| {
                let total = disk.total_space() as f64 / 1_073_741_824.0;
                let available = disk.available_space() as f64 / 1_073_741_824.0;
                DiskSnapshot {
                    mount: disk.mount_point().to_string_lossy().into_owned(),
                    used_gb: (total - available).max(0.0),
                    total_gb: total,
                    available_gb: available,
                }
            })
            .collect()
    }

    fn collect_networks(&self) -> Vec<NetworkSnapshot> {
        self.networks
            .iter()
            .map(|(name, data)| NetworkSnapshot {
                nic: name.to_string(),
                rx_bytes: data.total_received(),
                tx_bytes: data.total_transmitted(),
            })
            .collect()
    }

    fn collect_system(&self) -> SystemSnapshot {
        SystemSnapshot {
            hostname: System::host_name().unwrap_or_default(),
            os: System::long_os_version().unwrap_or_default(),
            arch: System::cpu_arch(),
            uptime_sec: System::uptime(),
        }
    }
}

/// Linux-only memory breakdown from `/proc/meminfo`. sysinfo exposes total /
/// free / available / swap but not cached, buffers or shared memory.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct LinuxMemoryDetails {
    cached_mb: Option<u64>,
    buffers_mb: Option<u64>,
    shared_mb: Option<u64>,
}

#[cfg(target_os = "linux")]
fn linux_memory_details() -> LinuxMemoryDetails {
    let Ok(text) = std::fs::read_to_string("/proc/meminfo") else {
        return LinuxMemoryDetails::default();
    };
    let mut details = LinuxMemoryDetails::default();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let kb = rest
            .split_whitespace()
            .next()
            .and_then(|value| value.parse::<u64>().ok());
        let Some(mb) = kb.map(|kb| kb / 1024) else {
            continue;
        };
        match key {
            "Cached" => details.cached_mb = Some(mb),
            "Buffers" => details.buffers_mb = Some(mb),
            "Shmem" => details.shared_mb = Some(mb),
            _ => {}
        }
    }
    details
}
