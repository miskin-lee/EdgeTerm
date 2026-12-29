//! Remote host sampling for the resource monitor.
//!
//! The monitor follows the active session: an SSH (or SFTP-over-SSH) tab
//! samples the machine it is connected to through a one-shot exec channel on
//! the same transport. The script uses only POSIX `sh` and files Linux
//! exposes in `/proc`, with best-effort fallbacks for other Unix hosts.

use std::collections::HashMap;
use std::time::Instant;

use super::stats::{
    CpuSnapshot, DiskSnapshot, MemorySnapshot, MonitorSnapshot, NetworkSnapshot, SystemSnapshot,
};

/// POSIX shell script sent to the remote host. Every record is one tab
/// separated line; the parser below knows the keys.
pub const REMOTE_STATS_SCRIPT: &str = r#"LC_ALL=C
export LC_ALL
printf 'EDGETERM-MON\t1\n'
printf 'hostname\t%s\n' "$(uname -n 2>/dev/null || hostname 2>/dev/null || true)"
printf 'arch\t%s\n' "$(uname -m 2>/dev/null || true)"
os=$(uname -s 2>/dev/null || true)
if [ -r /etc/os-release ]; then
  pretty=$(sed -n 's/^PRETTY_NAME=//p' /etc/os-release 2>/dev/null | head -n 1 | sed 's/^"//;s/"$//')
  [ -n "$pretty" ] && os=$pretty
fi
printf 'os\t%s\n' "$os"
if [ -r /proc/uptime ]; then
  read up _ < /proc/uptime
  printf 'uptime\t%s\n' "${up%%.*}"
fi
if [ -r /proc/loadavg ]; then
  read l1 l5 l15 _ < /proc/loadavg
  printf 'loadavg\t%s\t%s\t%s\n' "$l1" "$l5" "$l15"
fi
if [ -r /proc/meminfo ]; then
  awk '/^MemTotal:/ {t=$2} /^MemAvailable:/ {a=$2} /^MemFree:/ {f=$2} /^Buffers:/ {b=$2} /^Cached:/ {c=$2} /^Shmem:/ {s=$2} /^SwapTotal:/ {st=$2} /^SwapFree:/ {sf=$2} END { if (a == "") a=f+b+c; printf "mem\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n", t, t-a, a, f, b, c, s, st, sf }' /proc/meminfo
fi
if [ -r /proc/stat ]; then
  sample() {
    awk -v tag="$1" '/^cpu[0-9]* / { total=0; for (i=2; i<=NF; i++) total+=$i; printf "cpu_%s\t%s\t%s\t%s\n", tag, $1, total, $5+$6 }' /proc/stat
  }
  sample a
  sleep 0.25
  sample b
fi
df -kP 2>/dev/null | awk 'NR > 1 && NF >= 6 {
  if ($1 ~ /^(tmpfs|devtmpfs|udev|none|shm)$/) next
  mount=""
  for (i=6; i<=NF; i++) mount = (mount == "" ? $i : mount " " $i)
  printf "disk\t%s\t%s\t%s\t%s\n", mount, $3, $2, $4
}' || true
if [ -r /proc/net/dev ]; then
  awk 'NR > 2 {
    line=$0
    sub(/^[ \t]+/, "", line)
    split(line, a, ":")
    iface=a[1]
    gsub(/^[ \t]+|[ \t]+$/, "", iface)
    rest=a[2]
    sub(/^[ \t]+/, "", rest)
    n=split(rest, b, /[ \t]+/)
    if (n >= 9) printf "net\t%s\t%s\t%s\n", iface, b[1], b[9]
  }' /proc/net/dev
fi
exit 0
"#;

/// Parses the output of [`REMOTE_STATS_SCRIPT`] into a monitor snapshot.
pub fn parse_remote_stats(stdout: &str) -> Result<MonitorSnapshot, String> {
    let mut marker = false;
    let mut system = SystemSnapshot::default();
    let mut cpu_a: Vec<(String, f64, f64)> = Vec::new();
    let mut cpu_b: Vec<(String, f64, f64)> = Vec::new();
    let mut memory = MemorySnapshot::default();
    let mut load_avg = (0.0f32, 0.0f32, 0.0f32);
    let mut disks = Vec::new();
    let mut networks = Vec::new();

    for line in stdout.lines() {
        let mut fields = line.split('\t');
        let Some(key) = fields.next() else { continue };
        match key {
            "EDGETERM-MON" => marker = true,
            "hostname" => system.hostname = fields.next().unwrap_or_default().to_string(),
            "os" => system.os = fields.next().unwrap_or_default().to_string(),
            "arch" => system.arch = fields.next().unwrap_or_default().to_string(),
            "uptime" => {
                system.uptime_sec = fields
                    .next()
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0)
            }
            "loadavg" => {
                let one = fields.next().and_then(|v| v.parse::<f32>().ok());
                let five = fields.next().and_then(|v| v.parse::<f32>().ok());
                let fifteen = fields.next().and_then(|v| v.parse::<f32>().ok());
                if let (Some(one), Some(five), Some(fifteen)) = (one, five, fifteen) {
                    load_avg = (one, five, fifteen);
                }
            }
            "mem" => {
                let kb = |value: Option<&str>| -> Option<u64> {
                    value
                        .filter(|value| !value.is_empty())
                        .and_then(|value| value.parse::<u64>().ok())
                };
                let total = kb(fields.next()).unwrap_or(0);
                let used = kb(fields.next()).unwrap_or(0);
                let available = kb(fields.next());
                let free = kb(fields.next());
                let buffers = kb(fields.next());
                let cached = kb(fields.next());
                let shared = kb(fields.next());
                let swap_total = kb(fields.next());
                let swap_free = kb(fields.next());
                let swap_used = swap_total
                    .zip(swap_free)
                    .map(|(total, free)| total.saturating_sub(free));
                memory = MemorySnapshot {
                    used_mb: used / 1024,
                    total_mb: total / 1024,
                    available_mb: available.map(|kb| kb / 1024),
                    free_mb: free.map(|kb| kb / 1024),
                    cached_mb: cached.map(|kb| kb / 1024),
                    buffers_mb: buffers.map(|kb| kb / 1024),
                    shared_mb: shared.map(|kb| kb / 1024),
                    swap_used_mb: swap_used.map(|kb| kb / 1024),
                    swap_total_mb: swap_total.map(|kb| kb / 1024),
                };
            }
            "cpu_a" | "cpu_b" => {
                let Some(name) = fields.next() else { continue };
                let total = fields.next().and_then(|v| v.parse::<f64>().ok());
                let idle = fields.next().and_then(|v| v.parse::<f64>().ok());
                if let (Some(total), Some(idle)) = (total, idle) {
                    let entry = (name.to_string(), total, idle);
                    if key == "cpu_a" {
                        cpu_a.push(entry);
                    } else {
                        cpu_b.push(entry);
                    }
                }
            }
            "disk" => {
                let mount = fields.next().unwrap_or_default().to_string();
                let used_kb = fields.next().and_then(|v| v.parse::<f64>().ok());
                let total_kb = fields.next().and_then(|v| v.parse::<f64>().ok());
                let available_kb = fields
                    .next()
                    .filter(|v| !v.is_empty())
                    .and_then(|v| v.parse::<f64>().ok());
                if let (Some(used_kb), Some(total_kb)) = (used_kb, total_kb)
                    && total_kb > 0.0
                {
                    let available_kb = available_kb.unwrap_or((total_kb - used_kb).max(0.0));
                    disks.push(DiskSnapshot {
                        mount,
                        used_gb: used_kb / 1_048_576.0,
                        total_gb: total_kb / 1_048_576.0,
                        available_gb: available_kb / 1_048_576.0,
                    });
                }
            }
            "net" => {
                let nic = fields.next().unwrap_or_default().to_string();
                let rx = fields.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                let tx = fields.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                if !nic.is_empty() {
                    networks.push(NetworkSnapshot {
                        nic,
                        rx_bytes: rx,
                        tx_bytes: tx,
                    });
                }
            }
            _ => {}
        }
    }

    if !marker {
        return Err("the remote host did not answer the monitor query".into());
    }

    let mut cpu = combine_cpu(&cpu_a, &cpu_b);
    cpu.load_avg = load_avg;
    Ok(MonitorSnapshot {
        system,
        cpu,
        memory,
        disks,
        networks,
        sampled_at: Instant::now(),
    })
}

fn combine_cpu(a: &[(String, f64, f64)], b: &[(String, f64, f64)]) -> CpuSnapshot {
    let previous: HashMap<&str, (f64, f64)> = a
        .iter()
        .map(|(name, total, idle)| (name.as_str(), (*total, *idle)))
        .collect();
    let mut usage_percent = None;
    let mut per_core = Vec::new();
    let mut cores = 0u32;
    for (name, total, idle) in b {
        let usage = previous
            .get(name.as_str())
            .and_then(|(prev_total, prev_idle)| {
                let total_delta = total - prev_total;
                let idle_delta = idle - prev_idle;
                (total_delta > 0.0).then(|| {
                    ((total_delta - idle_delta).max(0.0) / total_delta * 100.0).clamp(0.0, 100.0)
                        as f32
                })
            });
        if name == "cpu" {
            usage_percent = usage;
        } else {
            cores += 1;
            per_core.push(usage.unwrap_or(0.0));
        }
    }
    if cores == 0 {
        cores = per_core.len() as u32;
    }
    CpuSnapshot {
        cores,
        usage_percent,
        per_core,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "EDGETERM-MON\t1\nhostname\tbox\nos\tLinux\narch\tx86_64\nuptime\t42\nmem\t2048000\t1024000\ncpu_a\tcpu\t100\t40\ncpu_a\tcpu0\t50\t20\ncpu_a\tcpu1\t50\t20\ncpu_b\tcpu\t200\t80\ncpu_b\tcpu0\t100\t40\ncpu_b\tcpu1\t100\t40\ndisk\t/\t1024\t4096\nnet\teth0\t123\t456\n";

    #[test]
    fn parses_load_memory_details_and_disk_available() {
        let sample = "EDGETERM-MON\t1\nloadavg\t0.50\t0.25\t0.10\nmem\t8000000\t4000000\t3000000\t1000000\t500000\t1200000\t200000\t2048000\t1024000\ndisk\t/\t1024\t4096\t3072\n";
        let snapshot = parse_remote_stats(sample).expect("sample parses");
        assert_eq!(snapshot.cpu.load_avg, (0.5, 0.25, 0.1));
        assert_eq!(snapshot.memory.available_mb, Some(3000000 / 1024));
        assert_eq!(snapshot.memory.free_mb, Some(1000000 / 1024));
        assert_eq!(snapshot.memory.buffers_mb, Some(500000 / 1024));
        assert_eq!(snapshot.memory.cached_mb, Some(1200000 / 1024));
        assert_eq!(snapshot.memory.shared_mb, Some(200000 / 1024));
        assert_eq!(snapshot.memory.swap_total_mb, Some(2048000 / 1024));
        assert_eq!(snapshot.memory.swap_used_mb, Some(1024000 / 1024));
        assert!((snapshot.disks[0].available_gb - 3072.0 / 1_048_576.0).abs() < 1e-6);
    }

    #[test]
    fn parses_remote_sample() {
        let snapshot = parse_remote_stats(SAMPLE).expect("sample parses");
        assert_eq!(snapshot.system.hostname, "box");
        assert_eq!(snapshot.system.uptime_sec, 42);
        assert_eq!(snapshot.memory.total_mb, 2000);
        assert_eq!(snapshot.memory.used_mb, 1000);
        let cpu = snapshot.cpu;
        assert_eq!(cpu.cores, 2);
        assert!((cpu.usage_percent.unwrap() - 60.0).abs() < 0.01);
        assert_eq!(cpu.per_core.len(), 2);
        assert!((cpu.per_core[0] - 60.0).abs() < 0.01);
        assert_eq!(snapshot.disks.len(), 1);
        assert_eq!(snapshot.disks[0].mount, "/");
        assert!((snapshot.disks[0].total_gb - 4096.0 / 1_048_576.0).abs() < 1e-6);
        assert_eq!(snapshot.networks[0].nic, "eth0");
        assert_eq!(snapshot.networks[0].rx_bytes, 123);
    }

    #[test]
    fn rejects_output_without_marker() {
        assert!(parse_remote_stats("hostname\tbox\n").is_err());
    }

    #[test]
    fn cpu_warming_up_without_delta_reports_none() {
        let snapshot = parse_remote_stats("EDGETERM-MON\t1\ncpu_b\tcpu\t100\t40\n").unwrap();
        assert!(snapshot.cpu.usage_percent.is_none());
    }
}
