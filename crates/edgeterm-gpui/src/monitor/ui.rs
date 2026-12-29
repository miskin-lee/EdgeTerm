//! Resource monitor panel rendering.
//!
//! Visual design ported from nyaterm's `resource_section_card`,
//! `resource_ring_gauge`, `resource_progress_bar` and info-cell layout,
//! re-implemented with bare gpui primitives (no gpui_kit / nyaterm-ui).

use std::time::Duration;

use gpui::prelude::*;
use gpui::{AnyElement, FontWeight, div, px, rgb};

use crate::state::EdgeTermApp;
use crate::theme::Theme;

/// nyaterm's font-size ladder, approximated in gpui px.
const FS_MICRO: f32 = 10.0;
const FS_COMPACT: f32 = 11.0;
const FS_CAPTION: f32 = 12.0;
const FS_RING_LABEL: f32 = 13.0;

impl EdgeTermApp {
    pub fn render_monitor_panel(&self, theme: Theme) -> AnyElement {
        let snapshot = self.monitor.snapshot.clone();
        let target_label = self.monitor_target_label();
        let error = self.monitor.error.clone();
        let mut cards = div()
            .id("monitor-scroll")
            .flex_grow(1.0)
            .min_h(px(0.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2();

        match snapshot {
            None => {
                cards = cards.child(
                    div()
                        .flex_grow(1.0)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(theme.fg_faint))
                        .text_size(px(FS_CAPTION))
                        .child(self.tr("Collecting system info…")),
                );
            }
            Some(snap) => {
                cards = cards
                    .child(self.render_system_card(&snap.system, theme))
                    .child(self.render_cpu_card(&snap.cpu, theme))
                    .child(self.render_memory_card(&snap.memory, theme));
                if !snap.disks.is_empty() {
                    cards = cards.child(self.render_disk_card(&snap.disks, theme));
                }
                if !snap.networks.is_empty() {
                    cards = cards.child(self.render_network_card(&snap.networks, theme));
                }
            }
        }

        let mut panel = div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.surface(theme.bg_panel, self.background_image_path.is_some()))
            .text_color(rgb(theme.fg))
            .text_size(px(FS_COMPACT))
            .p(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pb_1()
                    .child(
                        div()
                            .text_size(px(FS_MICRO))
                            .text_color(rgb(theme.fg_dim))
                            .child(self.tr("Following active session")),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(FS_MICRO))
                            .text_color(rgb(theme.fg_dim))
                            .child(target_label),
                    ),
            );
        if let Some(error) = error {
            panel = panel.child(
                div()
                    .pb_1()
                    .text_size(px(FS_MICRO))
                    .text_color(rgb(theme.red))
                    .child(
                        self.tr_args("Monitoring unavailable: {error}", &[("error", &error)])
                            .to_string(),
                    ),
            );
        }
        panel.child(cards).into_any_element()
    }

    // --- system overview (2-col info grid) ---------------------------------

    fn render_system_card(&self, sys: &crate::monitor::SystemSnapshot, theme: Theme) -> gpui::Div {
        let uptime = format_duration(Duration::from_secs(sys.uptime_sec));
        let hostname = if sys.hostname.is_empty() {
            self.tr("unknown").to_string()
        } else {
            sys.hostname.clone()
        };
        let os = if sys.os.is_empty() {
            self.tr("unknown").to_string()
        } else {
            sys.os.clone()
        };

        section_card(
            self.tr("System"),
            "",
            theme,
            self.background_image_path.is_some(),
            div()
                .grid()
                .grid_cols(2)
                .gap_x_3()
                .gap_y_1()
                .child(info_cell(theme, self.tr("Hostname"), hostname))
                .child(info_cell(theme, self.tr("Arch"), sys.arch.clone()).text_right())
                .child(info_cell(theme, self.tr("OS"), os))
                .child(info_cell(theme, self.tr("Uptime"), uptime).text_right()),
        )
    }

    // --- CPU (ring gauge + progress bar + per-core strip) -------------------

    fn render_cpu_card(&self, cpu: &crate::monitor::CpuSnapshot, theme: Theme) -> gpui::Div {
        let ratio = cpu.usage_percent_ratio();
        let label = match cpu.usage_percent {
            None => self.tr("--").to_string(),
            Some(v) => format!("{:.0}%", v),
        };
        let color = usage_color(ratio, theme);

        let body = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .child(ring_gauge(label, ratio, color, theme))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(FS_MICRO))
                                    .text_color(rgb(theme.fg_dim))
                                    .child(self.tr("Avg Usage")),
                            )
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(FS_COMPACT))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(color))
                                    .child(format_optional_percent(cpu.usage_percent)),
                            ),
                    )
                    .child(resource_progress_bar(ratio, color, theme))
                    .child(
                        div()
                            .text_right()
                            .font_family(mono_font())
                            .text_size(px(FS_MICRO))
                            .text_color(rgb(theme.fg_dim))
                            .child(if cpu.usage_percent.is_some() {
                                format!("{} {}", cpu.cores, self.tr("cores"))
                            } else {
                                self.tr("sampling").to_string()
                            }),
                    ),
            );

        let mut card = section_card(
            self.tr("CPU"),
            &format!("{} {}", cpu.cores, self.tr("cores")),
            theme,
            self.background_image_path.is_some(),
            body,
        );

        // Per-core mini bars (expanded strip).
        if !cpu.per_core.is_empty() {
            let mut cores = div().flex().flex_row().gap_0p5().flex_wrap().mt_1();
            for core_usage in &cpu.per_core {
                let w = core_usage.clamp(0.0, 100.0) * 1.5;
                let c = usage_color(*core_usage / 100.0, theme);
                cores = cores.child(div().w(px(w)).h(px(3.0)).rounded_xs().bg(rgb(c)));
            }
            card = card.child(cores);
        }

        card
    }

    // --- memory (ring gauge + progress bar + bytes row) ---------------------

    fn render_memory_card(&self, mem: &crate::monitor::MemorySnapshot, theme: Theme) -> gpui::Div {
        let ratio = mem.usage_percent() / 100.0;
        let label = format!("{:.0}%", mem.usage_percent());
        let color = usage_color(ratio, theme);
        let detail = format!(
            "{} / {}",
            format_bytes(mem.used_mb * 1024 * 1024),
            format_bytes(mem.total_mb * 1024 * 1024),
        );

        let body = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .child(ring_gauge(label, ratio, color, theme))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(FS_MICRO))
                                    .text_color(rgb(theme.fg_dim))
                                    .child(self.tr("RAM")),
                            )
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(FS_COMPACT))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(color))
                                    .child(format!("{:.0}%", mem.usage_percent())),
                            ),
                    )
                    .child(resource_progress_bar(ratio, color, theme))
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(FS_MICRO))
                            .text_color(rgb(theme.fg_dim))
                            .child(detail),
                    ),
            );

        section_card(
            self.tr("Memory"),
            "",
            theme,
            self.background_image_path.is_some(),
            body,
        )
    }

    // --- disks (border-separated rows) --------------------------------------

    fn render_disk_card(&self, disks: &[crate::monitor::DiskSnapshot], theme: Theme) -> gpui::Div {
        let mut rows = div().flex().flex_col();
        let total = disks.len();
        for (index, disk) in disks.iter().enumerate() {
            let ratio = disk.usage_percent() / 100.0;
            let color = usage_color(ratio, theme);
            rows = rows.child(
                div()
                    .when(index > 0, |d| d.pt_2())
                    .when(index + 1 < total, |d| {
                        d.pb_2().border_b_1().border_color(rgb(theme.border))
                    })
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .font_family(mono_font())
                                    .text_size(px(FS_COMPACT))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme.fg))
                                    .overflow_hidden()
                                    .child(disk.mount.clone()),
                            )
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(FS_COMPACT))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(color))
                                    .child(format_optional_percent(Some(disk.usage_percent()))),
                            ),
                    )
                    .child(resource_progress_bar(ratio, color, theme))
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(FS_MICRO))
                            .text_color(rgb(theme.fg_dim))
                            .child(format!(
                                "{} / {}",
                                format_bytes((disk.total_gb * 1_073_741_824.0) as u64),
                                format_bytes(
                                    ((disk.total_gb - disk.used_gb) * 1_073_741_824.0) as u64
                                ),
                            )),
                    ),
            );
        }

        section_card(
            self.tr("Disks"),
            &format!("{} {}", disks.len(), self.tr("mounts")),
            theme,
            self.background_image_path.is_some(),
            rows,
        )
    }

    // --- network (2-col RX/TX metric grid) ----------------------------------

    fn render_network_card(
        &self,
        networks: &[crate::monitor::NetworkSnapshot],
        theme: Theme,
    ) -> gpui::Div {
        let history = &self.monitor.history;
        let samples: Vec<_> = history.samples().iter().collect();
        let (prev, latest) = match samples.as_slice() {
            [.., prev, latest] => (Some(prev), latest),
            [single] => (None, single),
            _ => {
                return section_card(
                    self.tr("Network"),
                    self.tr("no data"),
                    theme,
                    self.background_image_path.is_some(),
                    div().child(self.tr("no data")),
                );
            }
        };
        let interval_sec = latest
            .sampled_at
            .duration_since(prev.map(|p| p.sampled_at).unwrap_or(latest.sampled_at))
            .as_secs_f64()
            .max(0.001);

        // Aggregate RX/TX across all interfaces for the top metric grid.
        let mut rx_total = 0.0f64;
        let mut tx_total = 0.0f64;
        for nic in networks {
            let prev_rx = prev
                .and_then(|p| p.networks.iter().find(|n| n.nic == nic.nic))
                .map(|n| n.rx_bytes)
                .unwrap_or(nic.rx_bytes);
            let prev_tx = prev
                .and_then(|p| p.networks.iter().find(|n| n.nic == nic.nic))
                .map(|n| n.tx_bytes)
                .unwrap_or(nic.tx_bytes);
            rx_total += (nic.rx_bytes.saturating_sub(prev_rx)) as f64 / interval_sec;
            tx_total += (nic.tx_bytes.saturating_sub(prev_tx)) as f64 / interval_sec;
        }

        let rx_color: u32 = 0x3b82f6; // nyaterm blue
        let tx_color: u32 = 0x22c55e; // nyaterm green

        let has_backdrop = self.background_image_path.is_some();
        let mut card = section_card(
            self.tr("Network"),
            &format!("{} {}", networks.len(), self.tr("interfaces")),
            theme,
            has_backdrop,
            div()
                .grid()
                .grid_cols(2)
                .gap_2()
                .child(network_metric(
                    theme,
                    self.tr("↓ Receive"),
                    rx_total,
                    rx_color,
                    has_backdrop,
                ))
                .child(network_metric(
                    theme,
                    self.tr("↑ Transmit"),
                    tx_total,
                    tx_color,
                    has_backdrop,
                )),
        );

        // Per-interface detail rows.
        for nic in networks {
            let prev_rx = prev
                .and_then(|p| p.networks.iter().find(|n| n.nic == nic.nic))
                .map(|n| n.rx_bytes)
                .unwrap_or(nic.rx_bytes);
            let prev_tx = prev
                .and_then(|p| p.networks.iter().find(|n| n.nic == nic.nic))
                .map(|n| n.tx_bytes)
                .unwrap_or(nic.tx_bytes);
            let rx_rate = (nic.rx_bytes.saturating_sub(prev_rx)) as f64 / interval_sec;
            let tx_rate = (nic.tx_bytes.saturating_sub(prev_tx)) as f64 / interval_sec;

            card = card.child(
                div()
                    .mt_1()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .text_size(px(FS_MICRO))
                    .child(div().text_color(rgb(theme.fg_dim)).child(nic.nic.clone()))
                    .child(div().font_family(mono_font()).child(format!(
                        "↓ {} ↑ {}",
                        format_bps(rx_rate),
                        format_bps(tx_rate)
                    ))),
            );
        }

        card
    }
}

// --- nyaterm-style primitives ------------------------------------------------

/// Card container: rounded border + bg + padding (nyaterm `resource_section_card`).
fn section_card(
    title: &str,
    action: &str,
    theme: Theme,
    has_backdrop: bool,
    body: impl IntoElement,
) -> gpui::Div {
    div()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme.border))
        .bg(theme.surface(theme.bg_panel_alt, has_backdrop))
        .px_3()
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_size(px(FS_CAPTION))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(theme.fg))
                        .child(title.to_string()),
                )
                .when(!action.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(FS_MICRO))
                            .text_color(rgb(theme.fg_dim))
                            .child(action.to_string()),
                    )
                }),
        )
        .child(body)
}

/// 56px circle with SVG arc progress track + fill, centered percentage.
/// Mirrors nyaterm's `NyaRingGauge` without gpui_kit's arc renderer:
/// the SVG draws a full border-colored track ring and a colored progress arc.
fn ring_gauge(label: String, ratio: f32, color: u32, theme: Theme) -> gpui::Div {
    let clamped = ratio.clamp(0.0, 1.0);
    let svg = ring_svg(clamped, color, theme.border);
    div()
        .size(px(56.0))
        .relative()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .absolute()
                .inset_0()
                .child(gpui::svg().data(svg.as_bytes()).size(px(56.0))),
        )
        .child(
            div()
                .font_family(mono_font())
                .text_size(px(FS_RING_LABEL))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(color))
                .child(label),
        )
}

/// Build an SVG string with a full track ring and a colored progress arc.
/// `size` is 56 viewbox units; stroke width 4 (nyaterm's inner-5 outer-radius diff).
fn ring_svg(ratio: f32, color: u32, track: u32) -> String {
    let cx = 28.0;
    let cy = 28.0;
    let r = 24.0; // radius so stroke (4px) stays inside 56 box
    let stroke = 4.0;
    let color_hex = format!("#{:06x}", color);
    let track_hex = format!("#{:06x}", track);
    // Arc path helper: from angle a0 to a1 (radians, 0 = top).
    let arc = |a0: f32, a1: f32| -> String {
        let large = if a1 - a0 > std::f32::consts::PI { 1 } else { 0 };
        let x0 = cx + r * (a0 - std::f32::consts::FRAC_PI_2).cos();
        let y0 = cy + r * (a0 - std::f32::consts::FRAC_PI_2).sin();
        let x1 = cx + r * (a1 - std::f32::consts::FRAC_PI_2).cos();
        let y1 = cy + r * (a1 - std::f32::consts::FRAC_PI_2).sin();
        format!("M {x0:.2} {y0:.2} A {r} {r} 0 {large} 1 {x1:.2} {y1:.2}")
    };
    // An SVG arc whose start and end points coincide is omitted by the spec,
    // so full circles are drawn with <circle> instead of a single arc.
    let track_ring = format!(
        r#"<circle cx="{cx}" cy="{cy}" r="{r}" stroke="{track_hex}" stroke-width="{stroke}" fill="none"/>"#
    );
    let progress_ring = if ratio >= 1.0 {
        format!(
            r#"<circle cx="{cx}" cy="{cy}" r="{r}" stroke="{color_hex}" stroke-width="{stroke}" fill="none"/>"#
        )
    } else if ratio > 0.001 {
        format!(
            r#"<path d="{}" stroke="{color_hex}" stroke-width="{stroke}" stroke-linecap="round" fill="none"/>"#,
            arc(0.0, ratio * std::f32::consts::TAU)
        )
    } else {
        String::new()
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 56 56" fill="none">
  {track_ring}
  {progress_ring}
</svg>"#
    )
}

/// nyaterm's `resource_progress_bar`: 5px height, border-colored track,
/// fill uses relative width (0.0–1.0), colored by usage threshold.
fn resource_progress_bar(ratio: f32, color: u32, theme: Theme) -> gpui::Div {
    let clamped = ratio.clamp(0.0, 1.0);
    div()
        .h(px(5.0))
        .w_full()
        .overflow_hidden()
        .rounded_sm()
        .bg(rgb(theme.border))
        .child(
            div()
                .h(px(5.0))
                .w(gpui::relative(clamped))
                .rounded_sm()
                .bg(rgb(color)),
        )
}

/// nyaterm's info cell: micro label on top, compact semibold value below.
fn info_cell(theme: Theme, label: &str, value: impl Into<String>) -> gpui::Div {
    div()
        .min_w_0()
        .child(
            div()
                .text_size(px(FS_MICRO))
                .text_color(rgb(theme.fg_faint))
                .child(label.to_string()),
        )
        .child(
            div()
                .font_family(mono_font())
                .text_size(px(FS_COMPACT))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme.fg))
                .overflow_hidden()
                .child(value.into()),
        )
}

/// nyaterm's network metric: labeled value with colored arrow.
fn network_metric(
    theme: Theme,
    label: &str,
    value: f64,
    color: u32,
    has_backdrop: bool,
) -> gpui::Div {
    div()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme.border))
        .bg(theme.surface(theme.bg_field, has_backdrop))
        .px_2()
        .py(px(6.0))
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_size(px(FS_MICRO))
                .text_color(rgb(theme.fg_faint))
                .child(label.to_string()),
        )
        .child(
            div()
                .font_family(mono_font())
                .text_size(px(FS_COMPACT))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(color))
                .child(format_bps(value)),
        )
}

// --- color & formatting helpers ----------------------------------------------

/// nyaterm's `resource_progress_color`: >=90% red, >=70% warning, else accent.
fn usage_color(ratio: f32, theme: Theme) -> u32 {
    if ratio >= 0.9 {
        theme.red
    } else if ratio >= 0.7 {
        theme.yellow
    } else {
        theme.accent
    }
}

fn format_optional_percent(value: Option<f32>) -> String {
    value
        .map(|v| format!("{:.1}%", v.clamp(0.0, 100.0)))
        .unwrap_or_else(|| "--".to_string())
}

fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.2} {}", UNITS[unit])
    } else if value < 100.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

fn format_bps(bytes_per_sec: f64) -> String {
    if bytes_per_sec <= 0.0 {
        return "0 B/s".to_string();
    }
    const UNITS: [&str; 4] = ["B/s", "KiB/s", "MiB/s", "GiB/s"];
    let mut value = bytes_per_sec;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

fn format_duration(duration: Duration) -> String {
    let secs = duration.as_secs();
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{}d {}h", days, hours)
    } else if hours > 0 {
        format!("{}h {}m", hours, mins)
    } else {
        format!("{}m", mins)
    }
}

fn mono_font() -> &'static str {
    "Cascadia Mono, Consolas, Courier New, monospace"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_svg_zero_ratio_has_track_only() {
        let svg = ring_svg(0.0, 0x3b82f6, 0x2b2b2b);
        assert!(svg.contains("<circle"));
        assert!(svg.contains("stroke=\"#2b2b2b\""));
        assert!(!svg.contains("#3b82f6"));
    }

    #[test]
    fn ring_svg_full_ratio_draws_two_full_circles() {
        let svg = ring_svg(1.0, 0x3b82f6, 0x2b2b2b);
        assert_eq!(svg.matches("<circle").count(), 2);
        assert!(svg.contains("stroke=\"#3b82f6\""));
        assert!(!svg.contains("<path"));
    }

    #[test]
    fn ring_svg_half_ratio_uses_small_arc_flag() {
        let svg = ring_svg(0.5, 0x3b82f6, 0x2b2b2b);
        assert!(svg.contains("A 24 24 0 0 1"));
    }
}
