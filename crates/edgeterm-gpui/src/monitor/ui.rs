//! Resource monitor panel rendering.
//!
//! Visual design aligned with nyaterm's `resource_section_card`,
//! `resource_ring_gauge`, `resource_progress_bar`, metric chips and info-cell
//! layout, re-implemented with bare gpui primitives (no gpui-kit dependency).

use std::time::Duration;

use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, IntoElement, Stateful, div, px, rgb};

use crate::monitor::stats::{
    CpuSnapshot, DiskSnapshot, MemorySnapshot, MonitorSnapshot, NetworkSnapshot, SystemSnapshot,
};
use crate::state::EdgeTermApp;
use crate::theme::Theme;
use crate::ui::tip;

/// nyaterm's rem ladder at a 16px root: 11 / 12 / 13 / 14.
const FS_MICRO: f32 = 11.0;
const FS_CAPTION: f32 = 12.0;
const FS_COMPACT: f32 = 13.0;
const FS_BODY: f32 = 14.0;

/// nyaterm's `resource_progress_color` critical threshold.
const CRITICAL_LOAD_COLOR: u32 = 0xfb7185;
const RX_COLOR: u32 = 0x3b82f6;
const TX_COLOR: u32 = 0x22c55e;
const GIB: f64 = 1_073_741_824.0;
const MIB: u64 = 1024 * 1024;
const INTERFACE_ROW_PX: f32 = 24.0;
const INTERFACE_VISIBLE_ROWS: usize = 5;

impl EdgeTermApp {
    pub fn render_monitor_panel(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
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

        if let Some(error) = error {
            cards = cards.child(
                div()
                    .text_size(px(FS_CAPTION))
                    .text_color(rgb(theme.fg_dim))
                    .child(
                        self.tr_args("Monitoring unavailable: {error}", &[("error", &error)])
                            .to_string(),
                    ),
            );
        }

        match snapshot {
            None => {
                cards = cards.child(empty_panel(
                    theme,
                    "ui/monitor-system.svg",
                    self.tr("Collecting system info…").to_string(),
                ));
            }
            Some(snap) => {
                cards = cards
                    .child(self.render_system_card(&snap.system, theme))
                    .child(self.render_cpu_card(&snap.cpu, theme, cx))
                    .child(self.render_memory_card(&snap.memory, theme, cx))
                    .child(self.render_network_card(&snap.networks, theme, cx))
                    .child(self.render_disk_card(&snap.disks, theme));
            }
        }

        div()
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
            )
            .child(cards)
            .into_any_element()
    }

    // --- system overview (2-col info grid) ---------------------------------

    fn render_system_card(&self, sys: &SystemSnapshot, theme: Theme) -> gpui::Div {
        let uptime = self.format_uptime(sys.uptime_sec);
        let hostname = if sys.hostname.is_empty() {
            self.tr("remote").to_string()
        } else {
            sys.hostname.clone()
        };
        let os = if sys.os.is_empty() {
            self.tr("unknown").to_string()
        } else {
            sys.os.clone()
        };

        section_card(
            theme,
            self.background_image_path.is_some(),
            Some("ui/monitor-system.svg"),
            self.tr("System"),
            None,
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

    fn format_uptime(&self, seconds: u64) -> String {
        let days = seconds / 86_400;
        if days == 0 {
            format_duration(Duration::from_secs(seconds))
        } else {
            let day_word = if days == 1 {
                "{count} day"
            } else {
                "{count} days"
            };
            self.tr_args(day_word, &[("count", &days.to_string())])
        }
    }

    // --- CPU (ring gauge + progress bar + load badges + per-core list) ------

    fn render_cpu_card(
        &self,
        cpu: &CpuSnapshot,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let has_backdrop = self.background_image_path.is_some();
        let ratio = cpu.usage_percent_ratio();
        let color = usage_color(ratio, theme);
        let ring_label = format_percent_0(cpu.usage_percent);
        let action = (!cpu.per_core.is_empty()).then(|| {
            toggle_button(
                "monitor-cpu-cores-toggle",
                format!("{} {}", cpu.per_core.len(), self.tr("CPU")),
                self.monitor.expanded.cpu_cores,
                theme,
                cx,
                |app| app.monitor.expanded.cpu_cores = !app.monitor.expanded.cpu_cores,
            )
            .into_any_element()
        });

        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(ring_gauge(ring_label, ratio, color, theme, has_backdrop))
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
                                            .text_size(px(FS_CAPTION))
                                            .text_color(rgb(theme.fg_dim))
                                            .child(self.tr("Avg Usage")),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono_font())
                                            .text_size(px(FS_COMPACT))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(color))
                                            .child(format_percent_1(cpu.usage_percent)),
                                    ),
                            )
                            .child(resource_progress_bar(ratio, theme))
                            .child(
                                div()
                                    .text_right()
                                    .font_family(mono_font())
                                    .text_size(px(FS_MICRO))
                                    .text_color(rgb(theme.fg_faint))
                                    .child(if cpu.usage_percent.is_some() {
                                        format!("{}C", cpu.cores)
                                    } else {
                                        self.tr("sampling").to_string()
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(3)
                    .gap_1()
                    .child(load_badge(
                        theme,
                        self.tr("1 min"),
                        cpu.load_avg.0,
                        has_backdrop,
                    ))
                    .child(load_badge(
                        theme,
                        self.tr("5 mins"),
                        cpu.load_avg.1,
                        has_backdrop,
                    ))
                    .child(load_badge(
                        theme,
                        self.tr("15 mins"),
                        cpu.load_avg.2,
                        has_backdrop,
                    )),
            );

        if self.monitor.expanded.cpu_cores && !cpu.per_core.is_empty() {
            let mut cores = div().flex().flex_col().gap_1().pt_1();
            for (index, usage) in cpu.per_core.iter().enumerate() {
                cores = cores.child(core_row(theme, index, *usage));
            }
            body = body.child(cores);
        }

        section_card(
            theme,
            has_backdrop,
            Some("ui/monitor-cpu.svg"),
            self.tr("CPU"),
            action,
            body,
        )
    }

    // --- memory (ring gauge + chips + details) ------------------------------

    fn render_memory_card(
        &self,
        mem: &MemorySnapshot,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let has_backdrop = self.background_image_path.is_some();
        let ratio = mem.usage_percent() / 100.0;
        let color = usage_color(ratio, theme);
        let total_mb = mem.memory_total_mb();
        let detail = format!(
            "{} / {}",
            format_bytes(mem.used_mb.saturating_mul(MIB)),
            format_bytes(total_mb.saturating_mul(MIB)),
        );

        let action = Some(
            toggle_button(
                "monitor-memory-details-toggle",
                self.tr("Details").to_string(),
                self.monitor.expanded.memory_details,
                theme,
                cx,
                |app| app.monitor.expanded.memory_details = !app.monitor.expanded.memory_details,
            )
            .into_any_element(),
        );

        let mut body = div().flex().flex_col().gap_2().child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(ring_gauge(
                    format_percent_0(Some(mem.usage_percent())),
                    ratio,
                    color,
                    theme,
                    has_backdrop,
                ))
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
                                        .text_size(px(FS_CAPTION))
                                        .text_color(rgb(theme.fg_dim))
                                        .child("RAM"),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font())
                                        .text_size(px(FS_COMPACT))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(color))
                                        .child(format_percent_0(Some(mem.usage_percent()))),
                                ),
                        )
                        .child(resource_progress_bar(ratio, theme))
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(FS_MICRO))
                                .text_color(rgb(theme.fg_dim))
                                .child(detail),
                        ),
                ),
        );

        let mut chips = div().flex().flex_wrap().gap_x_3().gap_y_1();
        if let Some(available_mb) = mem.available_mb {
            chips = chips.child(metric_chip(
                theme,
                self.tr("Available"),
                format_bytes(available_mb.saturating_mul(MIB)),
            ));
        }
        if let Some(cached_mb) = mem.cached_mb {
            chips = chips.child(metric_chip(
                theme,
                self.tr("Cache"),
                format_bytes(cached_mb.saturating_mul(MIB)),
            ));
        }
        body = body.child(chips);

        if self.monitor.expanded.memory_details {
            body = body.child(memory_details(theme, mem, self));
        }

        section_card(
            theme,
            has_backdrop,
            Some("ui/monitor-memory.svg"),
            self.tr("Memory"),
            action,
            body,
        )
    }

    // --- disks (border-separated rows) --------------------------------------

    fn render_disk_card(&self, disks: &[DiskSnapshot], theme: Theme) -> gpui::Div {
        let mut rows = div().flex().flex_col();
        if disks.is_empty() {
            rows = rows.child(
                div()
                    .py_2()
                    .text_size(px(FS_COMPACT))
                    .text_color(rgb(theme.fg_faint))
                    .child("-"),
            );
        } else {
            let total = disks.len();
            for (index, disk) in disks.iter().enumerate() {
                rows = rows.child(disk_row(theme, disk, index == 0, index + 1 == total, self));
            }
        }

        section_card(
            theme,
            self.background_image_path.is_some(),
            Some("ui/monitor-disk.svg"),
            self.tr("Disk"),
            None,
            rows,
        )
    }

    // --- network (2-col RX/TX metric grid + interface table) ----------------

    fn render_network_card(
        &self,
        networks: &[NetworkSnapshot],
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let has_backdrop = self.background_image_path.is_some();
        let pair = self.network_sample_pair();
        let interval = pair.map(|(_, _, interval)| interval).unwrap_or(1.0);

        let mut rx_total = None;
        let mut tx_total = None;
        if let (Some((prev, latest, _)), true) = (pair, !networks.is_empty()) {
            let mut rx = 0.0f64;
            let mut tx = 0.0f64;
            let mut found = false;
            for nic in networks {
                if let Some(rate) = interface_rate(prev, latest, &nic.nic, interval) {
                    rx += rate.0;
                    tx += rate.1;
                    found = true;
                }
            }
            if found {
                rx_total = Some(rx);
                tx_total = Some(tx);
            }
        }

        let count = networks.len();
        let interface_toggle = toggle_button(
            "monitor-network-interfaces-toggle",
            self.tr_args(
                "Interface rates ({count})",
                &[("count", &count.to_string())],
            ),
            self.monitor.expanded.network_interfaces,
            theme,
            cx,
            |app| {
                app.monitor.expanded.network_interfaces = !app.monitor.expanded.network_interfaces
            },
        );

        let mut body = div().flex().flex_col().gap_2().child(
            div()
                .grid()
                .grid_cols(2)
                .gap_2()
                .child(network_metric(
                    theme,
                    self.tr("Receive RX"),
                    rx_total,
                    "ui/arrow-down.svg",
                    RX_COLOR,
                    has_backdrop,
                ))
                .child(network_metric(
                    theme,
                    self.tr("Send TX"),
                    tx_total,
                    "ui/up.svg",
                    TX_COLOR,
                    has_backdrop,
                )),
        );

        body = body.child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x_2()
                .gap_y_1()
                .child(interface_toggle),
        );
        if self.monitor.expanded.network_interfaces {
            body = body.child(network_interfaces(
                theme,
                networks,
                pair,
                interval,
                self.tr("Interface"),
                self.tr("No interfaces available"),
            ));
        }

        section_card(
            theme,
            has_backdrop,
            Some("ui/monitor-network.svg"),
            self.tr("Network"),
            None,
            body,
        )
    }

    fn network_sample_pair(&self) -> Option<(&MonitorSnapshot, &MonitorSnapshot, f64)> {
        let samples = self.monitor.history.samples();
        let len = samples.len();
        if len < 2 {
            return None;
        }
        let prev = &samples[len - 2];
        let latest = &samples[len - 1];
        let interval = latest
            .sampled_at
            .duration_since(prev.sampled_at)
            .as_secs_f64()
            .max(0.001);
        Some((prev, latest, interval))
    }
}

// --- nyaterm-style primitives ------------------------------------------------

/// Card container: rounded border + bg + padding + 14px icon + optional action
/// (nyaterm `resource_section_card_with_action`).
fn section_card(
    theme: Theme,
    has_backdrop: bool,
    icon: Option<&'static str>,
    title: impl Into<String>,
    action: Option<AnyElement>,
    body: impl IntoElement,
) -> gpui::Div {
    let mut header = div().flex().items_center().gap_2();
    if let Some(path) = icon {
        header = header.child(mono_icon(path, theme.fg_dim, 14.0));
    }
    header = header.child(
        div()
            .min_w_0()
            .flex_1()
            .text_size(px(FS_CAPTION))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(theme.fg))
            .child(title.into()),
    );
    if let Some(action) = action {
        header = header.child(action);
    }

    div()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme.border))
        .bg(theme.surface(theme.bg_panel, has_backdrop))
        .px_3()
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap_2()
        .child(header)
        .child(body)
}

/// Empty / loading state: centered 24px icon + 14px muted copy.
fn empty_panel(theme: Theme, icon: &'static str, text: String) -> gpui::Div {
    div()
        .flex_grow(1.0)
        .min_h(px(0.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .px_4()
        .text_center()
        .child(
            gpui::svg()
                .size(px(24.0))
                .path(icon)
                .text_color(rgb(theme.fg_faint)),
        )
        .child(
            div()
                .text_size(px(FS_BODY))
                .text_color(rgb(theme.fg_dim))
                .child(text),
        )
}

/// 56px circle with a surface backing and an SVG ring gauge. Mirrors nyaterm's
/// `NyaRingGauge` geometry: 5px stroke, outer radius 27.5 / inner 22.5.
fn ring_gauge(
    label: String,
    ratio: f32,
    color: u32,
    theme: Theme,
    has_backdrop: bool,
) -> gpui::Div {
    let clamped = ratio.clamp(0.0, 1.0);
    let svg = ring_svg(clamped, color, theme.border);
    div()
        .relative()
        .size(px(56.0))
        .rounded_full()
        .bg(theme.surface(theme.bg_panel_alt, has_backdrop))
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
                .text_size(px(FS_COMPACT))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(color))
                .child(label),
        )
}

/// Build an SVG string with a full track ring and a colored progress arc.
/// `size` is 56 viewbox units; center radius 25 with a 5px stroke matches
/// nyaterm's inner/outer radius pair (22.5 / 27.5).
fn ring_svg(ratio: f32, color: u32, track: u32) -> String {
    let cx = 28.0;
    let cy = 28.0;
    let r = 25.0;
    let stroke = 5.0;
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

/// nyaterm's `resource_progress_bar`: 5px height, border-colored track, fill
/// colored by the shared load thresholds.
fn resource_progress_bar(ratio: f32, theme: Theme) -> gpui::Div {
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
                .bg(rgb(usage_color(clamped, theme))),
        )
}

/// nyaterm's info cell: micro label on top, compact semibold value below.
fn info_cell(theme: Theme, label: &str, value: impl Into<String>) -> gpui::Div {
    let value = truncate_chars(&value.into(), 42);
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
                .child(value),
        )
}

/// nyaterm's `resource_metric_chip`: dimmed micro label + muted caption value.
fn metric_chip(theme: Theme, label: impl Into<String>, value: impl Into<String>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            div()
                .text_size(px(FS_MICRO))
                .text_color(rgb(theme.fg_faint))
                .child(label.into()),
        )
        .child(
            div()
                .font_family(mono_font())
                .text_size(px(FS_CAPTION))
                .text_color(rgb(theme.fg_dim))
                .child(value.into()),
        )
}

/// nyaterm's `resource_load_badge`.
fn load_badge(theme: Theme, label: &str, value: f32, has_backdrop: bool) -> gpui::Div {
    div()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme.border))
        .bg(theme.surface(theme.bg_field, has_backdrop))
        .px_2()
        .py(px(6.0))
        .text_center()
        .child(
            div()
                .font_family(mono_font())
                .text_size(px(FS_COMPACT))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(theme.fg))
                .overflow_hidden()
                .child(format!("{value:.2}")),
        )
        .child(
            div()
                .mt(px(2.0))
                .text_size(px(FS_MICRO))
                .text_color(rgb(theme.fg_faint))
                .overflow_hidden()
                .child(label.to_string()),
        )
}

/// nyaterm's `resource_details_toggle`: ghost ghost-height (24px) caption button
/// with a chevron.
fn toggle_button(
    id: &'static str,
    label: String,
    expanded: bool,
    theme: Theme,
    cx: &mut Context<EdgeTermApp>,
    toggle: impl Fn(&mut EdgeTermApp) + 'static,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .h(px(24.0))
        .px(px(4.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .text_size(px(FS_CAPTION))
        .text_color(rgb(theme.fg_dim))
        .hover(move |style| style.text_color(rgb(theme.fg)).bg(rgb(theme.bg_hover)))
        .child(mono_icon(
            if expanded {
                "ui/chevron-down.svg"
            } else {
                "ui/chevron-right.svg"
            },
            theme.fg_dim,
            12.0,
        ))
        .child(label)
        .on_click(cx.listener(move |app, _, _, cx| {
            toggle(app);
            cx.notify();
        }))
}

/// nyaterm's per-core row: label, usage dot, meter, percentage.
fn core_row(theme: Theme, index: usize, usage: f32) -> gpui::Div {
    let ratio = (usage / 100.0).clamp(0.0, 1.0);
    div()
        .h(px(22.0))
        .flex()
        .items_center()
        .gap_1()
        .child(
            div()
                .w(px(44.0))
                .text_right()
                .font_family(mono_font())
                .text_size(px(FS_MICRO))
                .text_color(rgb(theme.fg_dim))
                .child(format!("cpu{index}")),
        )
        .child(
            div()
                .size(px(6.0))
                .rounded_full()
                .bg(rgb(usage_color(ratio, theme))),
        )
        .child(div().flex_1().child(resource_progress_bar(ratio, theme)))
        .child(
            div()
                .w(px(48.0))
                .text_right()
                .font_family(mono_font())
                .text_size(px(FS_MICRO))
                .text_color(rgb(theme.fg_dim))
                .child(format!("{usage:.1}%")),
        )
}

/// nyaterm's memory detail rows (free / buffers / shared / swap).
fn memory_details(theme: Theme, mem: &MemorySnapshot, app: &EdgeTermApp) -> gpui::Div {
    let row = |label: String, value: String| -> gpui::Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_size(px(FS_CAPTION))
            .text_color(rgb(theme.fg_dim))
            .child(label)
            .child(div().font_family(mono_font()).text_right().child(value))
    };
    let optional = |value: Option<u64>| -> String {
        value
            .map(|mb| format_bytes(mb.saturating_mul(MIB)))
            .unwrap_or_else(|| "\u{2014}".to_string())
    };

    let swap_value = match (mem.swap_total_mb, mem.swap_used_mb) {
        (Some(0), _) => app.tr("Not enabled").to_string(),
        (Some(total), used) => format!(
            "{} / {}",
            optional(used),
            format_bytes(total.saturating_mul(MIB))
        ),
        _ => "\u{2014} / \u{2014}".to_string(),
    };

    let details = div()
        .flex()
        .flex_col()
        .gap_1()
        .pt_1()
        .child(row(app.tr("Free").to_string(), optional(mem.free_mb)))
        .child(row(app.tr("Buffers").to_string(), optional(mem.buffers_mb)))
        .child(row(app.tr("Shared").to_string(), optional(mem.shared_mb)));

    let mut swap = div()
        .flex()
        .flex_col()
        .gap_1()
        .pt_1()
        .child(row(app.tr("Swap (used / total)").to_string(), swap_value));
    if let (Some(total), Some(used)) = (mem.swap_total_mb, mem.swap_used_mb)
        && total > 0
    {
        swap = swap.child(resource_progress_bar(used as f32 / total as f32, theme));
    }
    details.child(swap)
}

/// nyaterm's disk row: header + meter + total bytes + Available chip.
fn disk_row(
    theme: Theme,
    disk: &DiskSnapshot,
    first: bool,
    last: bool,
    app: &EdgeTermApp,
) -> gpui::Div {
    let ratio = disk.usage_percent() / 100.0;
    let color = usage_color(ratio, theme);
    let available_bytes = (disk.available_gb.max(0.0) * GIB) as u64;
    div()
        .when(!first, |this| this.pt_2())
        .when(!last, |this| {
            this.pb_2().border_b_1().border_color(rgb(theme.border))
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
                        .truncate()
                        .child(truncate_chars(&disk.mount, 42)),
                )
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(FS_COMPACT))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(color))
                        .child(format_percent_0(Some(disk.usage_percent()))),
                ),
        )
        .child(resource_progress_bar(ratio, theme))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x_2()
                .gap_y_1()
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(FS_MICRO))
                        .text_color(rgb(theme.fg_faint))
                        .child(format_bytes((disk.total_gb.max(0.0) * GIB) as u64)),
                )
                .child(metric_chip(
                    theme,
                    app.tr("Available"),
                    format_bytes(available_bytes),
                )),
        )
}

/// nyaterm's network metric tile: surface background, no border, arrow icon.
fn network_metric(
    theme: Theme,
    label: &str,
    value: Option<f64>,
    arrow: &'static str,
    color: u32,
    has_backdrop: bool,
) -> gpui::Div {
    div()
        .min_w_0()
        .rounded_md()
        .bg(theme.surface(theme.bg_panel_alt, has_backdrop))
        .p_2()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .text_size(px(FS_MICRO))
                .text_color(rgb(theme.fg_dim))
                .child(mono_icon(arrow, color, 11.0))
                .child(label.to_string()),
        )
        .child(
            div()
                .font_family(mono_font())
                .text_size(px(FS_COMPACT))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(color))
                .child(
                    value
                        .map(format_bps)
                        .unwrap_or_else(|| "\u{2014}".to_string()),
                ),
        )
}

/// nyaterm's per-interface rate table.
fn network_interfaces(
    theme: Theme,
    networks: &[NetworkSnapshot],
    pair: Option<(&MonitorSnapshot, &MonitorSnapshot, f64)>,
    interval: f64,
    interface_label: &str,
    empty_label: &str,
) -> gpui::Div {
    if networks.is_empty() {
        return div()
            .py_1()
            .text_size(px(FS_CAPTION))
            .text_color(rgb(theme.fg_faint))
            .child(empty_label.to_string());
    }

    let header = div()
        .flex()
        .gap_1()
        .text_size(px(FS_MICRO))
        .text_color(rgb(theme.fg_dim))
        .child(div().flex_1().min_w_0().child(interface_label.to_string()))
        .child(
            div()
                .w(px(72.0))
                .flex_none()
                .text_right()
                .text_color(rgb(RX_COLOR))
                .child("\u{2193} RX"),
        )
        .child(
            div()
                .w(px(72.0))
                .flex_none()
                .text_right()
                .text_color(rgb(TX_COLOR))
                .child("\u{2191} TX"),
        );

    let mut rows = div()
        .id("monitor-network-interface-rows")
        .w_full()
        .flex()
        .flex_col();
    for nic in networks {
        let rate =
            pair.and_then(|(prev, latest, _)| interface_rate(prev, latest, &nic.nic, interval));
        let name = nic.nic.clone();
        let rx = rate
            .map(|rate| format_bps(rate.0))
            .unwrap_or_else(|| "\u{2014}".to_string());
        let tx = rate
            .map(|rate| format_bps(rate.1))
            .unwrap_or_else(|| "\u{2014}".to_string());
        let row_id = format!("monitor-network-row-{name}");
        rows = rows.child(
            div()
                .id(row_id)
                .flex_none()
                .w_full()
                .h(px(INTERFACE_ROW_PX))
                .flex()
                .items_center()
                .gap_1()
                .text_size(px(FS_CAPTION))
                .rounded_sm()
                .child(
                    div()
                        .id(format!("monitor-network-name-{name}"))
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .truncate()
                        .text_color(rgb(theme.fg_dim))
                        .child(name.clone())
                        .tooltip(tip(name, theme)),
                )
                .child(
                    div()
                        .w(px(72.0))
                        .flex_none()
                        .text_right()
                        .font_family(mono_font())
                        .text_color(rgb(RX_COLOR))
                        .child(rx),
                )
                .child(
                    div()
                        .w(px(72.0))
                        .flex_none()
                        .text_right()
                        .font_family(mono_font())
                        .text_color(rgb(TX_COLOR))
                        .child(tx),
                ),
        );
    }

    let list = if networks.len() > INTERFACE_VISIBLE_ROWS {
        div()
            .w_full()
            .h(px(INTERFACE_VISIBLE_ROWS as f32 * INTERFACE_ROW_PX))
            .child(rows.h_full().overflow_y_scroll())
    } else {
        div().w_full().child(rows)
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .child(header)
        .child(list)
}

fn interface_rate(
    prev: &MonitorSnapshot,
    latest: &MonitorSnapshot,
    nic: &str,
    interval: f64,
) -> Option<(f64, f64)> {
    let previous = prev.networks.iter().find(|n| n.nic == nic)?;
    let current = latest.networks.iter().find(|n| n.nic == nic)?;
    Some((
        current.rx_bytes.saturating_sub(previous.rx_bytes) as f64 / interval,
        current.tx_bytes.saturating_sub(previous.tx_bytes) as f64 / interval,
    ))
}

// --- glyphs & color helpers --------------------------------------------------

fn mono_icon(path: &'static str, color: u32, size: f32) -> gpui::Svg {
    gpui::svg()
        .size(px(size))
        .flex_none()
        .path(path)
        .text_color(rgb(color))
}

/// nyaterm's `resource_progress_color` / `usage_color`: >=90% critical rose,
/// >=70% warning, else accent.
fn usage_color(ratio: f32, theme: Theme) -> u32 {
    threshold_color(ratio, theme.accent, theme.yellow)
}

fn threshold_color(ratio: f32, normal: u32, warning: u32) -> u32 {
    if ratio >= 0.9 {
        CRITICAL_LOAD_COLOR
    } else if ratio >= 0.7 {
        warning
    } else {
        normal
    }
}

fn truncate_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else {
        let mut out: String = value.chars().take(max).collect();
        out.push('\u{2026}');
        out
    }
}

fn format_percent_0(value: Option<f32>) -> String {
    value
        .map(|v| format!("{:.0}%", v.clamp(0.0, 100.0)))
        .unwrap_or_else(|| "--".to_string())
}

fn format_percent_1(value: Option<f32>) -> String {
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
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

fn mono_font() -> &'static str {
    "JetBrains Mono, Cascadia Mono, Consolas, Courier New, monospace"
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
        assert!(svg.contains("A 25 25 0 0 1"));
        assert!(svg.contains("stroke-width=\"5\""));
    }

    #[test]
    fn load_thresholds_match_reference_colors() {
        assert_eq!(threshold_color(0.65, 0x111111, 0x222222), 0x111111);
        assert_eq!(threshold_color(0.75, 0x111111, 0x222222), 0x222222);
        assert_eq!(
            threshold_color(0.95, 0x111111, 0x222222),
            CRITICAL_LOAD_COLOR
        );
    }

    #[test]
    fn truncates_long_values_with_ellipsis() {
        assert_eq!(truncate_chars("short", 42), "short");
        let long = "x".repeat(50);
        let truncated = truncate_chars(&long, 42);
        assert_eq!(truncated.chars().count(), 43);
        assert!(truncated.ends_with('\u{2026}'));
    }
}
