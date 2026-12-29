//! Workspace rendering: recursive split layout, pane tab strips, terminal
//! screen rows and the find overlay.

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, MouseButton, MouseDownEvent, ScrollDelta, Window, canvas, div,
    linear_color_stop, linear_gradient, px, rgb, rgba,
};

use edgeterm_core::model::SessionKind;

use crate::layout::SPLITTER_PX;
use crate::state::{
    EdgeTermApp, FindToggle, FocusKind, LayoutNode, SessionUi, SplitDir, SplitDir::*, TabDropZone,
};
use crate::theme::Theme;
use crate::ui::{ClickExt, accent_button, dot, muted, ui_button};

fn tab_menu_item(
    label: impl Into<String>,
    shortcut: Option<String>,
    disabled: bool,
    action: crate::state::ContextAction,
) -> crate::state::ContextItem {
    crate::state::ContextItem {
        label: label.into(),
        shortcut,
        disabled,
        action,
        separator: false,
        checked: None,
        mark: None,
        children: Vec::new(),
        indent: 0,
        ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
    }
}

fn shortcut_or_none(label: String) -> Option<String> {
    (!label.is_empty()).then_some(label)
}

/// One of the six particles that fall through a running tab.
struct TabParticle {
    left: f32,
    width: f32,
    height: f32,
    duration: f32,
    delay: f32,
    finish_delay: f32,
}

const TAB_PARTICLES: [TabParticle; 6] = [
    TabParticle {
        left: 0.18,
        width: 3.0,
        height: 4.0,
        duration: 1.42,
        delay: 0.0,
        finish_delay: 0.0,
    },
    TabParticle {
        left: 0.32,
        width: 4.0,
        height: 4.0,
        duration: 1.55,
        delay: -0.92,
        finish_delay: 70.0,
    },
    TabParticle {
        left: 0.46,
        width: 3.0,
        height: 4.0,
        duration: 1.18,
        delay: -0.34,
        finish_delay: 140.0,
    },
    TabParticle {
        left: 0.61,
        width: 3.0,
        height: 3.0,
        duration: 1.72,
        delay: -1.14,
        finish_delay: 0.0,
    },
    TabParticle {
        left: 0.75,
        width: 4.0,
        height: 4.0,
        duration: 1.38,
        delay: -0.58,
        finish_delay: 70.0,
    },
    TabParticle {
        left: 0.87,
        width: 3.0,
        height: 4.0,
        duration: 1.90,
        delay: -1.42,
        finish_delay: 140.0,
    },
];

struct ParticleFrame {
    opacity: f32,
    scale: f32,
    dx: f32,
    dy: f32,
}

fn running_particle(particle: &TabParticle, elapsed: f32) -> ParticleFrame {
    let local = ((elapsed - particle.delay) / particle.duration).rem_euclid(1.0);
    let opacity = if local < 0.14 {
        0.95 * (local / 0.14)
    } else if local < 0.74 {
        0.95 + (0.58 - 0.95) * ((local - 0.14) / 0.60)
    } else {
        0.58 * (1.0 - (local - 0.74) / 0.26)
    };
    ParticleFrame {
        opacity,
        scale: 0.7 - 0.35 * local,
        dx: -1.0 + 3.0 * local,
        dy: -3.0 + 35.0 * local,
    }
}

fn finish_particle(particle: &TabParticle, elapsed_ms: f32) -> Option<ParticleFrame> {
    let local = (elapsed_ms - particle.finish_delay) / 680.0;
    if !(0.0..=1.0).contains(&local) {
        return None;
    }
    let opacity = if local < 0.24 {
        local / 0.24
    } else {
        1.0 - (local - 0.24) / 0.76
    };
    Some(ParticleFrame {
        opacity,
        scale: 0.7 + 0.65 * local,
        dx: local,
        dy: -3.0 + 27.0 * local,
    })
}

fn blend_rgb(from: u32, to: u32, amount: f32) -> u32 {
    let channel = |shift: u32| {
        let left = ((from >> shift) & 0xff) as f32;
        let right = ((to >> shift) & 0xff) as f32;
        ((left + (right - left) * amount).round().clamp(0.0, 255.0) as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

impl EdgeTermApp {
    pub fn render_workspace(
        &self,
        theme: Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut workspace = div()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col();
        if self.background_image_path.is_none() {
            workspace = workspace.bg(rgb(theme.bg_app));
        }
        workspace
            .child({
                let (w, h) = self.workspace_pixels();
                self.render_layout_node(&self.layout, &[], w, h, theme, cx)
            })
            .into_any_element()
    }

    fn render_layout_node(
        &self,
        node: &LayoutNode,
        path: &[usize],
        extent_w: f32,
        extent_h: f32,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            LayoutNode::Leaf(pane_id) => self.render_pane(pane_id, theme, cx),
            LayoutNode::Split {
                direction,
                children,
                sizes,
            } => {
                let total: f32 = if sizes.len() == children.len() && sizes.iter().sum::<f32>() > 0.0
                {
                    sizes.iter().sum()
                } else {
                    children.len() as f32
                };
                let mut container = div()
                    .relative()
                    .flex()
                    .flex_row()
                    .flex_grow(1.0)
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .when(*direction == Column, |d| d.flex_col());
                let count = children.len();
                let usable_w = extent_w.max(1.0);
                let usable_h = extent_h.max(1.0);
                let mut splitters = Vec::new();
                let mut offset = 0.0;
                for (index, child) in children.iter().enumerate() {
                    let weight = sizes.get(index).copied().unwrap_or(1.0) / total;
                    let (child_w, child_h) = if *direction == Row {
                        (usable_w * weight, extent_h)
                    } else {
                        (extent_w, usable_h * weight)
                    };
                    let mut wrapper = div()
                        .flex()
                        .flex_grow(weight)
                        .flex_basis(px(0.0))
                        .min_w(px(0.0))
                        .min_h(px(0.0));
                    let child_path = {
                        let mut next = path.to_vec();
                        next.push(index);
                        next
                    };
                    if index + 1 < count {
                        let drag_path = path.to_vec();
                        let start_sizes = sizes.clone();
                        let dir = *direction;
                        let extent = if dir == Row { usable_w } else { usable_h };
                        let hit = SPLITTER_PX;
                        let splitter = div()
                            .absolute()
                            .hover(move |style| style.bg(gpui::rgba((theme.accent << 8) | 0x55)))
                            .when(dir == Row, |d| {
                                d.top(px(0.0))
                                    .h_full()
                                    .left(px(offset - hit / 2.0))
                                    .w(px(hit))
                                    .cursor_col_resize()
                            })
                            .when(dir == Column, |d| {
                                d.left(px(0.0))
                                    .w_full()
                                    .top(px(offset - hit / 2.0))
                                    .h(px(hit))
                                    .cursor_row_resize()
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.begin_pane_split_drag(
                                        drag_path.clone(),
                                        index,
                                        dir,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                        extent,
                                        start_sizes.clone(),
                                        cx,
                                    );
                                }),
                            );
                        splitters.push(splitter);
                    }
                    wrapper = wrapper.child(self.render_layout_node(
                        child,
                        &child_path,
                        child_w,
                        child_h,
                        theme,
                        cx,
                    ));
                    container = container.child(wrapper);
                    offset += if *direction == Row { child_w } else { child_h };
                }
                for splitter in splitters {
                    container = container.child(splitter);
                }
                container.into_any_element()
            }
        }
    }

    fn render_tab_strip(&self, pane_id: &str, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = self.panes.get(pane_id) else {
            return div().into_any_element();
        };
        let active_id = pane.active_tab.clone();
        let marker = self
            .tab_drag
            .as_ref()
            .filter(|drag| drag.active)
            .and_then(|drag| drag.target.as_ref())
            .filter(|target| target.pane_id == pane_id)
            .and_then(|target| match target.zone {
                TabDropZone::Strip { index } => Some(index),
                _ => None,
            });
        let has_backdrop = self.background_image_path.is_some();
        let (scroll_x, overflow_left, overflow_right) = self.tab_strip_scroll_state(pane_id);
        let strip_map = self.tab_strip_bounds.clone();
        let strip_key = pane_id.to_string();
        let view_map = self.tab_view_bounds.clone();
        let view_key = pane_id.to_string();
        let content_map = self.tab_content_bounds.clone();
        let content_key = pane_id.to_string();
        let wheel_pane = pane_id.to_string();

        let mut content = div()
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .h_full()
            .flex_shrink_0()
            .left(px(-scroll_x))
            .child(
                canvas(
                    move |bounds, _, _| {
                        content_map.lock().insert(content_key.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full(),
            );
        for (index, tab_id) in pane.tabs.iter().enumerate() {
            if marker == Some(index) {
                content = content.child(Self::tab_drop_marker(theme));
            }
            let Some(session) = self.sessions.get(tab_id) else {
                continue;
            };
            let selected = active_id.as_deref() == Some(tab_id.as_str());
            let color = session
                .profile
                .color
                .as_deref()
                .and_then(crate::state::color_hex_to_u32)
                .unwrap_or(theme.accent);
            let state_color = match session.state {
                crate::state::ConnState::Connected => theme.green,
                crate::state::ConnState::Connecting => theme.yellow,
                crate::state::ConnState::Error => theme.red,
                crate::state::ConnState::Closed => theme.fg_faint,
            };
            let is_dragging = self
                .tab_drag
                .as_ref()
                .is_some_and(|drag| drag.active && drag.tab_id == *tab_id);
            let has_cross_pane_target = is_dragging
                && self
                    .tab_drag
                    .as_ref()
                    .is_some_and(|drag| drag.target.is_some());
            let tab_click = tab_id.clone();
            let tab_close = tab_id.clone();
            let menu_tab = tab_id.clone();
            let drag_tab = tab_id.clone();
            let drag_pane = pane_id.to_string();
            let tab_bounds = self.tab_bounds.clone();
            let bounds_key = tab_id.clone();
            let completing =
                !selected && session.command_activity == crate::state::CommandActivity::Complete;
            // Over a backdrop the strip already carries the translucent terminal
            // tint; tabs only add a light overlay so the image stays visible.
            let tab_bg = if has_backdrop {
                if selected {
                    rgba((theme.bg_active << 8) | 0x40)
                } else if completing {
                    rgba((color << 8) | 0x1f)
                } else {
                    rgba(0x00000000)
                }
            } else if selected {
                rgb(theme.bg_active)
            } else if completing {
                rgb(blend_rgb(theme.bg_panel, color, 0.12))
            } else {
                rgb(theme.bg_panel)
            };
            let tab_hover_bg = if has_backdrop {
                rgba((theme.bg_hover << 8) | 0x59)
            } else {
                rgb(theme.bg_hover)
            };
            let tab = div()
                .id(format!("tab-{tab_id}"))
                .relative()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .h_full()
                .px_2()
                .max_w(px(210.0))
                .flex_shrink_0()
                .overflow_hidden()
                .bg(tab_bg)
                .when(selected, |d| d.border_b_2().border_color(rgb(color)))
                .when(has_cross_pane_target, |d| d.opacity(0.55))
                .text_size(px(12.0))
                .text_color(rgb(if selected { theme.fg } else { theme.fg_dim }))
                .cursor_pointer()
                .hover(move |style| style.bg(tab_hover_bg))
                .tooltip(crate::ui::tip(
                    match session.activity_label() {
                        Some(activity) => format!(
                            "{} · {} · {}",
                            session.profile.protocol().to_uppercase(),
                            session.address(),
                            self.tr(&activity)
                        ),
                        None => format!(
                            "{} · {}",
                            session.profile.protocol().to_uppercase(),
                            session.address()
                        ),
                    },
                    theme,
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.activate_tab(&tab_click, cx);
                        this.begin_tab_drag(
                            &drag_tab,
                            &drag_pane,
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                            cx,
                        );
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.tab_context_menu(
                            menu_tab.clone(),
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                            cx,
                        );
                    }),
                )
                .child(
                    canvas(
                        move |bounds, _, _| {
                            tab_bounds.lock().insert(bounds_key.clone(), bounds);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .size_full(),
                )
                .when(completing, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(0.0))
                            .left(px(0.0))
                            .right(px(0.0))
                            .h(px(2.0))
                            .bg(rgb(color)),
                    )
                });
            let tab = if !selected {
                match self.render_tab_particles(session, color) {
                    Some(layer) => tab.child(layer),
                    None => tab,
                }
            } else {
                tab
            };
            let tab = tab
                .child(dot(state_color))
                .when(
                    session.command_activity == crate::state::CommandActivity::Running,
                    |d| d.child(dot(theme.accent)),
                )
                .when(
                    session.command_activity == crate::state::CommandActivity::Complete,
                    |d| d.child(dot(theme.green)),
                )
                .child(div().min_w(px(0.0)).truncate().child(session.title()))
                .child(
                    div()
                        .px_1()
                        .rounded_sm()
                        .text_color(rgb(theme.fg_faint))
                        .hover(move |style| {
                            style
                                .bg(rgb(theme.red))
                                .text_color(rgb(theme.accent_contrast))
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.request_close_session(&tab_close, cx);
                            }),
                        )
                        .child("×"),
                );
            content = content.child(tab);
        }
        if let Some(marker_index) = marker
            && marker_index >= pane.tabs.len()
        {
            content = content.child(Self::tab_drop_marker(theme));
        }

        let viewport = div()
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .h_full()
            .overflow_x_hidden()
            .child(
                canvas(
                    move |bounds, _, _| {
                        view_map.lock().insert(view_key.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full(),
            )
            .on_scroll(cx.listener(move |this, event: &gpui::ScrollEvent, _, cx| {
                let delta = match event.delta {
                    ScrollDelta::Lines(point) => {
                        if point.x != 0.0 {
                            point.x
                        } else {
                            point.y
                        }
                    }
                    ScrollDelta::Pixels(point) => {
                        let x = f32::from(point.x);
                        if x != 0.0 { x } else { f32::from(point.y) }
                    }
                };
                if delta != 0.0 {
                    // GPUI's wheel delta points opposite to DOM scroll
                    // offsets, so invert it to keep tabs scrolling with the
                    // wheel direction.
                    this.scroll_tab_strip_by(&wheel_pane, -delta, cx);
                }
            }))
            .child(content);

        let strip_bg = if has_backdrop {
            self.terminal_background(theme)
        } else {
            rgb(theme.bg_panel)
        };
        let mut strip = div()
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .h(px(28.0))
            .flex_shrink_0()
            .bg(strip_bg)
            .border_b_1()
            .border_color(rgb(theme.border))
            .overflow_x_hidden()
            .child(
                canvas(
                    move |bounds, _, _| {
                        strip_map.lock().insert(strip_key.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full(),
            )
            .child(viewport);

        let mut actions = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .h_full()
            .gap_1();
        if overflow_left || overflow_right {
            let pane_left = pane_id.to_string();
            let pane_right = pane_id.to_string();
            let pane_list = pane_id.to_string();
            let left_enabled = overflow_left;
            let right_enabled = overflow_right;
            actions = actions
                .child(
                    crate::ui::small_button("‹", theme)
                        .when(!left_enabled, |d| d.opacity(0.35))
                        .id(crate::ui::next_click_id())
                        .tooltip(crate::ui::tip(self.tr("Scroll Left").to_string(), theme))
                        .clickable(cx.listener(move |this, _, _, cx| {
                            if left_enabled {
                                this.scroll_tab_strip_by_tab(&pane_left, -1, cx);
                            }
                        })),
                )
                .child(
                    crate::ui::small_button("›", theme)
                        .when(!right_enabled, |d| d.opacity(0.35))
                        .id(crate::ui::next_click_id())
                        .tooltip(crate::ui::tip(self.tr("Scroll Right").to_string(), theme))
                        .clickable(cx.listener(move |this, _, _, cx| {
                            if right_enabled {
                                this.scroll_tab_strip_by_tab(&pane_right, 1, cx);
                            }
                        })),
                )
                .child(
                    crate::ui::small_button("▾", theme)
                        .id(crate::ui::next_click_id())
                        .tooltip(crate::ui::tip(self.tr("All sessions").to_string(), theme))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.tab_list_menu(
                                    &pane_list,
                                    f32::from(event.position.x) - 180.0,
                                    f32::from(event.position.y) + 4.0,
                                    cx,
                                );
                            }),
                        ),
                );
        }
        let always_map = self.tab_actions_bounds.clone();
        let always_key = pane_id.to_string();
        actions = actions.child(
            div()
                .relative()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .pr_1()
                .child(
                    canvas(
                        move |bounds, _, _| {
                            always_map.lock().insert(always_key.clone(), bounds);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .size_full(),
                )
                .child(crate::ui::small_button("◫", theme).clickable(cx.listener(
                    |this, _, _, cx| {
                        this.split_active(SplitDir::Row, cx);
                    },
                )))
                .child(crate::ui::small_button("⬓", theme).clickable(cx.listener(
                    |this, _, _, cx| {
                        this.split_active(SplitDir::Column, cx);
                    },
                )))
                .child(crate::ui::small_button("＋", theme).clickable(cx.listener(
                    |this, _, _, cx| {
                        this.request_new_session(cx);
                    },
                ))),
        );
        strip = strip.child(actions);
        strip.into_any_element()
    }

    /// "All sessions" list menu opened from the dropdown button when tabs overflow.
    pub fn tab_list_menu(&mut self, pane_id: &str, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(pane_id) else {
            return;
        };
        let active = pane.active_tab.clone();
        let tabs = pane.tabs.clone();
        let items = tabs
            .iter()
            .filter_map(|tab_id| {
                let session = self.sessions.get(tab_id)?;
                let number = session.number.to_string();
                let title = session.title();
                let label = match session.activity_label() {
                    Some(activity) => {
                        let activity = self.tr(&activity);
                        self.tr_args(
                            "{number}. {title} · {activity}",
                            &[
                                ("number", number.as_str()),
                                ("title", title.as_str()),
                                ("activity", activity),
                            ],
                        )
                    }
                    None => self.tr_args(
                        "{number}. {title}",
                        &[("number", number.as_str()), ("title", title.as_str())],
                    ),
                };
                Some(crate::state::ContextItem {
                    label,
                    shortcut: None,
                    disabled: false,
                    action: crate::state::ContextAction::ActivateTab(tab_id.clone()),
                    separator: false,
                    checked: Some(active.as_deref() == Some(tab_id.as_str())),
                    mark: Some(crate::state::ContextMark::Radio),
                    children: Vec::new(),
                    indent: 0,
                    ..crate::state::ContextItem::blank(crate::state::ContextAction::Copy)
                })
            })
            .collect();
        self.context_menu = Some(crate::state::ContextMenu {
            x,
            y,
            items,
            align_right: false,
        });
        cx.notify();
    }

    fn tab_drop_marker(theme: Theme) -> AnyElement {
        div()
            .w(px(2.0))
            .h(px(18.0))
            .flex_shrink_0()
            .bg(rgb(theme.accent))
            .rounded_sm()
            .into_any_element()
    }

    /// Draws the animated stream bar and falling particles over a background
    /// tab whose command is still running, or the completion burst once it
    /// finishes.
    fn render_tab_particles(&self, session: &SessionUi, color: u32) -> Option<AnyElement> {
        let elapsed = self.activity_origin.elapsed().as_secs_f32();
        let base: gpui::Hsla = rgb(color).into();
        let mut layer = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .overflow_hidden();
        let mut visible = false;
        match session.command_activity {
            crate::state::CommandActivity::Running => {
                visible = true;
                let cycle = (elapsed / 1.7).rem_euclid(2.0);
                let phase = if cycle > 1.0 { 2.0 - cycle } else { cycle };
                let eased = phase * phase * (3.0 - 2.0 * phase);
                let left = -0.45 + 0.9 * eased;
                let transparent = gpui::Hsla { a: 0.0, ..base };
                let bright = gpui::Hsla {
                    l: (base.l + 0.18).min(1.0),
                    a: 0.95,
                    ..base
                };
                layer = layer.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(gpui::relative(left))
                        .w(gpui::relative(1.0))
                        .h(px(2.0))
                        .bg(linear_gradient(
                            90.0,
                            linear_color_stop(transparent, 0.0),
                            linear_color_stop(bright, 1.0),
                        ))
                        .opacity(0.9),
                );
                for particle in &TAB_PARTICLES {
                    let frame = running_particle(particle, elapsed);
                    layer = layer.child(
                        div()
                            .absolute()
                            .top(px(-4.0 + frame.dy))
                            .left(gpui::relative(particle.left))
                            .ml(px(frame.dx))
                            .w(px(particle.width * frame.scale))
                            .h(px(particle.height * frame.scale))
                            .rounded_full()
                            .bg(rgb(color))
                            .opacity(frame.opacity),
                    );
                }
            }
            crate::state::CommandActivity::Complete => {
                if let Some(started) = session.completed_at {
                    let elapsed_ms = started.elapsed().as_secs_f32() * 1000.0;
                    if elapsed_ms < 900.0 {
                        for particle in &TAB_PARTICLES {
                            if let Some(frame) = finish_particle(particle, elapsed_ms) {
                                visible = true;
                                layer = layer.child(
                                    div()
                                        .absolute()
                                        .top(px(-4.0 + frame.dy))
                                        .left(gpui::relative(particle.left))
                                        .ml(px(frame.dx))
                                        .w(px(particle.width * frame.scale))
                                        .h(px(particle.height * frame.scale))
                                        .rounded_full()
                                        .bg(rgb(color))
                                        .opacity(frame.opacity),
                                );
                            }
                        }
                    }
                }
            }
            crate::state::CommandActivity::Idle => {}
        }
        visible.then(|| layer.into_any_element())
    }

    pub fn tab_context_menu(&mut self, id: String, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(pane_id) = self
            .sessions
            .get(&id)
            .map(|session| session.pane_id.clone())
        else {
            return;
        };
        let ids = self
            .panes
            .get(&pane_id)
            .map(|pane| pane.tabs.clone())
            .unwrap_or_default();
        let index = ids.iter().position(|tab| tab == &id);
        let len = ids.len();
        let connecting = self
            .sessions
            .get(&id)
            .is_some_and(|session| session.state == crate::state::ConnState::Connecting);
        let close_key = shortcut_or_none(self.settings.shortcuts.label("closeSession"));
        let split_right_key = shortcut_or_none(self.settings.shortcuts.label("splitRight"));
        let split_down_key = shortcut_or_none(self.settings.shortcuts.label("splitDown"));
        let others: Vec<String> = ids.iter().filter(|tab| *tab != &id).cloned().collect();
        let left: Vec<String> = index
            .map(|i| ids.iter().take(i).cloned().collect())
            .unwrap_or_default();
        let right: Vec<String> = index
            .map(|i| ids.iter().skip(i + 1).cloned().collect())
            .unwrap_or_default();
        let mut items = vec![tab_menu_item(
            "Save Session…",
            None,
            connecting || !self.sessions.contains_key(&id),
            crate::state::ContextAction::SaveSessionTab(id.clone()),
        )];
        items.push(crate::state::ContextItem::separator());
        items.push(tab_menu_item(
            "Close",
            close_key,
            false,
            crate::state::ContextAction::CloseTabs(vec![id.clone()]),
        ));
        items.push(tab_menu_item(
            "Close Others",
            None,
            len < 2,
            crate::state::ContextAction::CloseTabs(others),
        ));
        items.push(tab_menu_item(
            "Close to the Left",
            None,
            index.unwrap_or(0) == 0,
            crate::state::ContextAction::CloseTabs(left),
        ));
        items.push(tab_menu_item(
            "Close to the Right",
            None,
            index.is_none() || index.is_some_and(|i| i >= len.saturating_sub(1)),
            crate::state::ContextAction::CloseTabs(right),
        ));
        items.push(tab_menu_item(
            "Close All",
            None,
            false,
            crate::state::ContextAction::CloseTabs(ids),
        ));
        items.push(crate::state::ContextItem::separator());
        items.push(tab_menu_item(
            "Duplicate Tab",
            None,
            false,
            crate::state::ContextAction::DuplicateTab(id.clone()),
        ));
        items.push(tab_menu_item(
            "Split Right",
            split_right_key,
            false,
            crate::state::ContextAction::SplitTab(id.clone(), crate::state::SplitDir::Row),
        ));
        items.push(tab_menu_item(
            "Split Down",
            split_down_key,
            false,
            crate::state::ContextAction::SplitTab(id.clone(), crate::state::SplitDir::Column),
        ));
        self.context_menu = Some(crate::state::ContextMenu {
            x,
            y,
            items,
            align_right: false,
        });
        cx.notify();
    }

    fn render_pane(&self, pane_id: &str, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let is_active = self.active_pane == pane_id;
        let active_tab = self
            .panes
            .get(pane_id)
            .and_then(|pane| pane.active_tab.clone());
        let pane_map = self.pane_bounds.clone();
        let pane_key = pane_id.to_string();
        let mut pane = div()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0))
            .relative()
            .when(self.background_image_path.is_none(), |d| {
                d.bg(rgb(theme.term_bg))
            })
            .border_1()
            .border_color(rgb(if is_active {
                theme.accent_soft
            } else {
                theme.border
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        pane_map.lock().insert(pane_key.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full(),
            )
            .child(self.render_tab_strip(pane_id, theme, cx));
        match active_tab.and_then(|id| self.sessions.get(&id)) {
            Some(session) => {
                if session.is_file_session() {
                    pane = pane.child(self.render_file_workspace(session, theme, cx));
                } else if let Some(tmux) = session.tmux.as_ref().filter(|tmux| tmux.visible) {
                    pane = pane.child(self.render_tmux_workspace(session, tmux, theme, cx));
                } else {
                    pane = pane.child(self.render_terminal(session, is_active, theme, cx));
                }
            }
            None => {
                pane = pane.child(self.render_empty_pane(theme, cx));
            }
        }
        if let Some(zone) = self
            .tab_drag
            .as_ref()
            .filter(|drag| drag.active)
            .and_then(|drag| drag.target.as_ref())
            .filter(|target| target.pane_id == pane_id)
            .map(|target| target.zone.clone())
        {
            let overlay = match zone {
                TabDropZone::Center => Some(div().absolute().size_full()),
                TabDropZone::Left => Some(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .w(gpui::relative(0.5))
                        .h_full(),
                ),
                TabDropZone::Right => Some(
                    div()
                        .absolute()
                        .right(px(0.0))
                        .top(px(0.0))
                        .w(gpui::relative(0.5))
                        .h_full(),
                ),
                TabDropZone::Up => Some(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .w_full()
                        .h(gpui::relative(0.5)),
                ),
                TabDropZone::Down => Some(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .bottom(px(0.0))
                        .w_full()
                        .h(gpui::relative(0.5)),
                ),
                TabDropZone::Strip { .. } => None,
            };
            if let Some(overlay) = overlay {
                pane = pane.child(
                    overlay
                        .bg(rgba((theme.accent << 8) | 0x22))
                        .border_1()
                        .border_color(rgb(theme.accent)),
                );
            }
        }
        pane.into_any_element()
    }

    fn render_tmux_workspace(
        &self,
        session: &SessionUi,
        tmux: &crate::tmux::TmuxSession,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_size = self.settings.font_size;
        let line_h = self.terminal_line_height();
        let terminal_font = self.terminal_font();
        let bg_image_active = self.background_image_path.is_some();
        let terminal_bg = self.terminal_background(theme);
        let mut container = div()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0))
            .when(!bg_image_active, |d| d.bg(rgb(theme.term_bg)));
        let mut toolbar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .h(px(24.0))
            .flex_shrink_0()
            .px_2()
            .bg(theme.surface(theme.bg_panel, bg_image_active))
            .border_b_1()
            .border_color(rgb(theme.border))
            .text_size(px(11.0));
        if !tmux.connected {
            let message = tmux.error.clone().unwrap_or_else(|| {
                self.tr("Session disconnected — reconnect to use tmux")
                    .to_string()
            });
            toolbar = toolbar
                .child(muted(message, theme).min_w(px(0.0)).truncate())
                .child(
                    ui_button(self.tr("Reconnect"), theme)
                        .flex_shrink_0()
                        .clickable(cx.listener({
                            let id = session.id.clone();
                            move |this, _, _, cx| this.reconnect_session(&id, cx)
                        })),
                );
        }
        let mut windows = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .overflow_hidden();
        for window in &tmux.windows {
            let id = window.id.clone();
            let selected = tmux.active_window.as_deref() == Some(window.id.as_str());
            windows = windows.child(
                div()
                    .id(format!("tmux-window-{}", window.id))
                    .px_1()
                    .flex_shrink_0()
                    .rounded_sm()
                    .when(selected, |d| {
                        d.bg(rgb(theme.bg_active))
                            .border_b_1()
                            .border_color(rgb(theme.accent))
                    })
                    .text_color(rgb(if selected { theme.fg } else { theme.fg_dim }))
                    .cursor_pointer()
                    .clickable(cx.listener(move |this, _, _, cx| {
                        this.tmux_select_window(&id, cx);
                    }))
                    .child(window.name.clone()),
            );
        }
        toolbar = toolbar
            .child(windows)
            .child(
                crate::ui::small_button("＋", theme)
                    .flex_shrink_0()
                    .clickable(cx.listener(|this, _, _, cx| this.tmux_new_window(cx))),
            )
            .child(
                crate::ui::small_button("◫", theme)
                    .flex_shrink_0()
                    .clickable(cx.listener(|this, _, _, cx| this.tmux_split(true, cx))),
            )
            .child(
                crate::ui::small_button("⬓", theme)
                    .flex_shrink_0()
                    .clickable(cx.listener(|this, _, _, cx| this.tmux_split(false, cx))),
            )
            .child(
                crate::ui::small_button("×", theme)
                    .flex_shrink_0()
                    .clickable(cx.listener(|this, _, _, cx| this.request_close_tmux_pane(cx))),
            )
            .child(
                crate::ui::small_button(self.tr("Detach"), theme)
                    .flex_shrink_0()
                    .clickable(cx.listener(|this, _, _, cx| this.tmux_detach(cx))),
            );
        // While disconnected the message above already carries the error.
        if tmux.connected
            && let Some(error) = &tmux.error
        {
            toolbar = toolbar.child(
                div()
                    .flex_shrink_0()
                    .max_w(px(160.0))
                    .text_color(rgb(theme.red))
                    .truncate()
                    .child(self.error_text(error)),
            );
        }
        container = container.child(toolbar);
        let area_bounds = self.tmux_area_bounds.clone();
        let mut area = div()
            .relative()
            .flex_grow(1.0)
            .min_h(px(0.0))
            .w_full()
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, _, _| {
                        *area_bounds.lock() = Some(bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        let Some(window) = tmux
            .windows
            .iter()
            .find(|window| tmux.active_window.as_deref() == Some(window.id.as_str()))
            .or_else(|| tmux.windows.first())
        else {
            area = area.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .text_color(rgb(theme.fg_faint))
                    .child(self.tr("Waiting for tmux panes...")),
            );
            return container.child(area).into_any_element();
        };
        let root = &window.layout;
        let total_cols = root.cols.max(1) as f32;
        let total_rows = root.rows.max(1) as f32;
        for leaf in crate::tmux_protocol::tmux_leaves(root) {
            let Some(pane_id) = leaf.pane.as_deref() else {
                continue;
            };
            let Some(pane) = tmux.panes.get(pane_id) else {
                continue;
            };
            let active = tmux.active_pane.as_deref() == Some(pane_id);
            let select_id = pane_id.to_string();
            let runs = pane.view.render_rows(
                &theme,
                active && self.cursor_visible,
                crate::terminal::CursorShape::Block,
                if active && self.find.open {
                    Some(&self.find.highlight)
                } else {
                    None
                },
                pane.selection,
                pane.view.cached_scrollback(),
            );
            let mut grid = div().flex().flex_col().size_full().overflow_hidden();
            for row_runs in runs {
                let mut row = div()
                    .flex()
                    .flex_row()
                    .h(px(line_h))
                    .flex_shrink_0()
                    .whitespace_nowrap();
                let mut run_start_col = 0u16;
                for run in row_runs {
                    let start_col = run_start_col;
                    run_start_col = run_start_col.saturating_add(run.cols);
                    if run.text.is_empty() {
                        continue;
                    }
                    let cell_bg = if run.bg == theme.term_bg {
                        rgba(0x00000000)
                    } else {
                        rgb(run.bg)
                    };
                    let mut span = div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .w(px(self.terminal_run_width(start_col, run.cols)))
                        .font(terminal_font.clone())
                        .text_size(px(font_size))
                        .line_height(px(line_h))
                        .text_color(rgb(run.fg))
                        .bg(cell_bg);
                    if run.bold {
                        span = span.font_weight(gpui::FontWeight::BOLD);
                    }
                    if run.italic {
                        span = span.italic();
                    }
                    if run.underline {
                        span = span.underline();
                    }
                    row = row.child(span.child(run.text));
                }
                grid = grid.child(row);
            }
            let mut pane_div = div()
                .id(format!("tmux-pane-{pane_id}"))
                .absolute()
                .left(gpui::relative(leaf.x as f32 / total_cols))
                .top(gpui::relative(leaf.y as f32 / total_rows))
                .w(gpui::relative(leaf.cols as f32 / total_cols))
                .h(gpui::relative(leaf.rows as f32 / total_rows))
                .overflow_hidden()
                .bg(terminal_bg)
                .border_1()
                .border_color(rgb(if active { theme.accent } else { theme.border }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        this.tmux_pane_mouse_down(
                            &select_id,
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                            event.click_count,
                            cx,
                        );
                    }),
                )
                .on_scroll(cx.listener({
                    let scroll_pane = pane_id.to_string();
                    move |this, event: &gpui::ScrollEvent, _, cx| {
                        let lines = match event.delta {
                            ScrollDelta::Lines(point) => point.y.round() as i32,
                            ScrollDelta::Pixels(point) => {
                                (f32::from(point.y) / line_h.max(8.0)).round() as i32
                            }
                        };
                        if lines != 0 {
                            this.tmux_pane_scrolled(&scroll_pane, lines, cx);
                        }
                    }
                }))
                .child(
                    canvas(
                        {
                            let bounds_map = self.tmux_pane_bounds.clone();
                            let key = pane_id.to_string();
                            move |bounds, _, _| {
                                bounds_map.lock().insert(key.clone(), bounds);
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
                .child(grid);
            if !pane.ready {
                pane_div = pane_div.child(
                    div()
                        .absolute()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(theme.fg_faint))
                        .text_size(px(11.0))
                        .child(self.tr("Restoring tmux pane...")),
                );
            }
            area = area.child(pane_div);
        }
        for (pane_id, direction, (left, top, width, height)) in tmux_dividers(root) {
            let is_row = matches!(direction, crate::tmux_protocol::TmuxDirection::Row);
            let drag_pane = pane_id.clone();
            area = area.child(
                div()
                    .id(format!(
                        "tmux-divider-{}-{pane_id}",
                        if is_row { "row" } else { "col" }
                    ))
                    .absolute()
                    .left(gpui::relative(left))
                    .top(gpui::relative(top))
                    .w(gpui::relative(width))
                    .h(gpui::relative(height))
                    .when(is_row, |d| d.cursor_col_resize())
                    .when(!is_row, |d| d.cursor_row_resize())
                    .hover(move |s| s.bg(rgb(theme.accent)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.begin_tmux_resize(
                                &drag_pane,
                                direction,
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                                cx,
                            );
                        }),
                    ),
            );
        }
        container.child(area).into_any_element()
    }

    /// The buffer cell under a window point inside a tmux pane.
    fn tmux_cell_at(&mut self, pane_id: &str, x: f32, y: f32) -> Option<(usize, u16)> {
        let bounds = *self.tmux_pane_bounds.lock().get(pane_id)?;
        let session_id = self.active_session_id()?;
        let cell_w = self.terminal_cell_width();
        let line_h = self.terminal_line_height();
        let pane = self
            .sessions
            .get_mut(&session_id)?
            .tmux
            .as_mut()?
            .panes
            .get_mut(pane_id)?;
        let cols = pane.view.cols.max(1) as f32;
        let rows = pane.view.rows.max(1) as f32;
        let left = f32::from(bounds.origin.x);
        let top = f32::from(bounds.origin.y);
        let col = (((x - left) / cell_w).floor()).clamp(0.0, cols - 1.0) as u16;
        let row = (((y - top) / line_h).floor()).clamp(0.0, rows - 1.0) as usize;
        let scrollback = pane.view.cached_scrollback();
        let abs_row = pane.view.visible_top_abs(scrollback) + row;
        Some((abs_row, col))
    }

    pub fn tmux_pane_mouse_down(
        &mut self,
        pane_id: &str,
        x: f32,
        y: f32,
        click_count: usize,
        cx: &mut Context<Self>,
    ) {
        self.tmux_select_pane(pane_id, cx);
        self.focus_kind = crate::state::FocusKind::Terminal;
        let Some((row, col)) = self.tmux_cell_at(pane_id, x, y) else {
            return;
        };
        let Some(session_id) = self.active_session_id() else {
            return;
        };
        let Some(tmux) = self
            .sessions
            .get_mut(&session_id)
            .and_then(|session| session.tmux.as_mut())
        else {
            return;
        };
        let Some(pane) = tmux.panes.get_mut(pane_id) else {
            return;
        };
        if click_count >= 2 {
            pane.selection = pane.view.word_span(row, col, click_count >= 3);
            pane.drag_anchor = None;
            self.tmux_selecting = None;
        } else {
            pane.selection = Some(((row, col), (row, col)));
            pane.drag_anchor = Some((row, col));
            self.tmux_selecting = Some(pane_id.to_string());
        }
        let copy = self.settings.copy_on_select && pane.selection.is_some();
        if copy {
            self.copy_selection(cx);
        }
        cx.notify();
    }

    pub fn tmux_pane_mouse_move(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(pane_id) = self.tmux_selecting.clone() else {
            return;
        };
        let Some(cell) = self.tmux_cell_at(&pane_id, x, y) else {
            return;
        };
        let Some(session_id) = self.active_session_id() else {
            return;
        };
        if let Some(pane) = self
            .sessions
            .get_mut(&session_id)
            .and_then(|session| session.tmux.as_mut())
            .and_then(|tmux| tmux.panes.get_mut(&pane_id))
            && let Some(anchor) = pane.drag_anchor
        {
            pane.selection = Some((anchor, cell));
        }
        cx.notify();
    }

    pub fn tmux_pane_mouse_up(&mut self, cx: &mut Context<Self>) {
        if self.tmux_selecting.take().is_some() && self.settings.copy_on_select {
            self.copy_selection(cx);
        }
        cx.notify();
    }

    /// Starts dragging the divider left of or above `pane`.
    pub fn begin_tmux_resize(
        &mut self,
        pane: &str,
        direction: crate::tmux_protocol::TmuxDirection,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.active_session_id() else {
            return;
        };
        let Some(tmux) = self
            .sessions
            .get(&session_id)
            .and_then(|session| session.tmux.as_ref())
        else {
            return;
        };
        let Some(window) = tmux
            .windows
            .iter()
            .find(|window| tmux.active_window.as_deref() == Some(window.id.as_str()))
            .or_else(|| tmux.windows.first())
        else {
            return;
        };
        let root = &window.layout;
        let extent = match direction {
            crate::tmux_protocol::TmuxDirection::Row => root.cols.max(1) as f32,
            crate::tmux_protocol::TmuxDirection::Column => root.rows.max(1) as f32,
        };
        let area = *self.tmux_area_bounds.lock();
        let (width, height) = area
            .map(|bounds| (f32::from(bounds.size.width), f32::from(bounds.size.height)))
            .unwrap_or((800.0, 480.0));
        let px_extent = match direction {
            crate::tmux_protocol::TmuxDirection::Row => width,
            crate::tmux_protocol::TmuxDirection::Column => height,
        };
        self.tmux_resize_drag = Some(crate::state::TmuxResizeDrag {
            pane: pane.to_string(),
            direction,
            start_x: x,
            start_y: y,
            cell: (px_extent / extent).max(1.0),
            sent: 0,
            remainder: 0.0,
        });
        cx.notify();
    }

    pub fn drag_tmux_resize(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(drag) = self.tmux_resize_drag.clone() else {
            return;
        };
        let delta = match drag.direction {
            crate::tmux_protocol::TmuxDirection::Row => (x - drag.start_x) / drag.cell,
            crate::tmux_protocol::TmuxDirection::Column => (y - drag.start_y) / drag.cell,
        };
        let whole = (delta + drag.remainder).trunc();
        let send = whole as i32 - drag.sent;
        if send == 0 {
            return;
        }
        if let Some(session_id) = self.active_session_id()
            && let Some(tmux) = self
                .sessions
                .get(&session_id)
                .and_then(|session| session.tmux.as_ref())
        {
            tmux.resize_pane(&drag.pane, drag.direction, send);
        }
        if let Some(state) = self.tmux_resize_drag.as_mut() {
            state.sent = whole as i32;
        }
        cx.notify();
    }

    pub fn end_tmux_resize(&mut self, cx: &mut Context<Self>) {
        self.tmux_resize_drag = None;
        cx.notify();
    }

    pub fn tmux_select_window(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(session_id) = self.active_session_id()
            && let Some(tmux) = self
                .sessions
                .get_mut(&session_id)
                .and_then(|session| session.tmux.as_mut())
        {
            tmux.select_window(id);
        }
        cx.notify();
    }

    pub fn tmux_select_pane(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(session_id) = self.active_session_id()
            && let Some(tmux) = self
                .sessions
                .get_mut(&session_id)
                .and_then(|session| session.tmux.as_mut())
        {
            tmux.select_pane(id);
        }
        cx.notify();
    }

    pub fn tmux_new_window(&mut self, cx: &mut Context<Self>) {
        if let Some(session_id) = self.active_session_id()
            && let Some(tmux) = self
                .sessions
                .get_mut(&session_id)
                .and_then(|session| session.tmux.as_mut())
        {
            tmux.new_window();
        }
        cx.notify();
    }

    pub fn tmux_split(&mut self, right: bool, cx: &mut Context<Self>) {
        if let Some(session_id) = self.active_session_id()
            && let Some(tmux) = self
                .sessions
                .get_mut(&session_id)
                .and_then(|session| session.tmux.as_mut())
        {
            tmux.split(right);
        }
        cx.notify();
    }

    /// Closing a tmux pane kills the program running in it, so ask first.
    pub fn request_close_tmux_pane(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id() else {
            return;
        };
        let pane = self
            .sessions
            .get(&session_id)
            .and_then(|session| session.tmux.as_ref())
            .and_then(|tmux| tmux.active_pane.clone());
        let Some(pane) = pane else {
            return;
        };
        self.dialog = Some(crate::state::Dialog::Message {
            title: self.tr("Close tmux pane").to_string(),
            body: self
                .tr("The program running in this pane will be terminated.")
                .to_string(),
        });
        self.pending_tmux_close = Some((session_id, pane));
        self.focus_kind = FocusKind::Dialog;
        cx.notify();
    }

    pub fn tmux_detach(&mut self, cx: &mut Context<Self>) {
        if let Some(session_id) = self.active_session_id()
            && let Some(tmux) = self
                .sessions
                .get_mut(&session_id)
                .and_then(|session| session.tmux.as_mut())
        {
            tmux.detach();
        }
        cx.notify();
    }

    pub fn render_tab_drag_ghost(&self, theme: Theme) -> Option<AnyElement> {
        let drag = self
            .tab_drag
            .as_ref()
            .filter(|drag| drag.active && drag.target.is_some())?;
        let session = self.sessions.get(&drag.tab_id)?;
        let label = session.title();
        let max_left = (self.window_size.0 - 230.0).max(4.0);
        let max_top = (self.window_size.1 - 34.0).max(4.0);
        Some(
            div()
                .absolute()
                .left(px((drag.x + 14.0).min(max_left).max(4.0)))
                .top(px((drag.y + 14.0).min(max_top).max(4.0)))
                .max_w(px(220.0))
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(rgb(theme.bg_panel))
                .border_1()
                .border_color(rgb(theme.border_strong))
                .shadow_lg()
                .opacity(0.92)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(12.0))
                .text_color(rgb(theme.fg))
                .child(label)
                .into_any_element(),
        )
    }

    fn render_empty_pane(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .items_center()
            .justify_center()
            .gap_3()
            .when(self.background_image_path.is_none(), |d| {
                d.bg(rgb(theme.bg_app))
            })
            .child(
                div()
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(16.0))
                    .child(self.tr("No session is open")),
            )
            .child(
                div()
                    .text_color(rgb(theme.fg_faint))
                    .text_size(px(12.0))
                    .child(self.tr("Select a session to connect")),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(
                        accent_button(self.tr("New Session..."), theme).clickable(cx.listener(
                            |this, _, _, cx| {
                                this.request_new_session(cx);
                            },
                        )),
                    )
                    .child(
                        ui_button(self.tr("Quick Local Shell"), theme).clickable(cx.listener(
                            |this, _, _, cx| {
                                this.open_quick_local_shell(cx);
                            },
                        )),
                    ),
            )
            .into_any_element()
    }

    fn render_terminal(
        &self,
        session: &SessionUi,
        is_active: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(term) = session.term.as_ref() else {
            return self.render_empty_pane(theme, cx);
        };
        let font_size = self.settings.font_size;
        let line_h = self.terminal_line_height();
        let terminal_font = self.terminal_font();
        let terminal_bg = self.terminal_background(theme);
        let find_highlight = if self.find.open {
            Some(&self.find.highlight)
        } else {
            None
        };
        let rows = term.render_rows(
            &theme,
            self.cursor_visible || !is_active,
            crate::terminal::CursorShape::from_setting(&self.settings.cursor_style),
            find_highlight,
            session.selection,
            session.scrollback_len,
        );
        let mut rows_col = div()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0));
        let gutter_shown = self.gutter_width() > 0.0 && !term.screen().alternate_screen();
        let first_abs_row = session
            .scrollback_len
            .saturating_sub(term.screen().scrollback());
        let mut gutter_times: std::collections::HashMap<i64, gpui::SharedString> =
            std::collections::HashMap::new();
        for (row_index, runs) in rows.into_iter().enumerate() {
            let mut row = div()
                .flex()
                .flex_row()
                .h(px(line_h))
                .flex_shrink_0()
                .whitespace_nowrap();
            if gutter_shown
                && let Some(gutter) = self.render_gutter_cell(
                    term,
                    first_abs_row + row_index,
                    theme,
                    line_h,
                    &mut gutter_times,
                )
            {
                row = row.child(gutter);
            }
            let mut run_start_col = 0u16;
            for run in runs {
                let start_col = run_start_col;
                run_start_col = run_start_col.saturating_add(run.cols);
                let cell_bg = if run.bg == theme.term_bg {
                    rgba(0x00000000)
                } else {
                    rgb(run.bg)
                };
                let mut span = div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .w(px(self.terminal_run_width(start_col, run.cols)))
                    .font(terminal_font.clone())
                    .text_size(px(font_size))
                    .line_height(px(line_h))
                    .text_color(rgb(run.fg))
                    .bg(cell_bg);
                if run.bold {
                    span = span.font_weight(gpui::FontWeight::BOLD);
                }
                if run.italic {
                    span = span.italic();
                }
                if run.underline {
                    span = span.underline();
                }
                match run.cursor {
                    crate::terminal::CursorShape::Bar => {
                        span = span.border_l_2().border_color(rgb(theme.term_cursor));
                    }
                    crate::terminal::CursorShape::Underline => {
                        span = span.border_b_2().border_color(rgb(theme.term_cursor));
                    }
                    _ => {}
                }
                row = row.child(span.child(run.text));
            }
            rows_col = rows_col.child(row);
        }

        let bounds_map = self.terminal_bounds.clone();
        let capture_id = session.id.clone();
        let click_id = session.id.clone();
        let click_id_right = session.id.clone();
        let scroll_id = session.id.clone();
        let grid = div()
            .relative()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0))
            .overflow_hidden()
            .bg(terminal_bg)
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(bounds) = bounds.first().copied() {
                    bounds_map.lock().insert(capture_id.clone(), bounds);
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.terminal_mouse_down(&click_id, event, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.terminal_mouse_down(&click_id_right, event, cx);
                }),
            )
            .on_scroll(cx.listener(move |this, event: &gpui::ScrollEvent, _, cx| {
                let lines = match event.delta {
                    ScrollDelta::Lines(point) => point.y.round() as i32,
                    ScrollDelta::Pixels(point) => {
                        (f32::from(point.y) / line_h.max(8.0)).round() as i32
                    }
                };
                if lines != 0 {
                    let cell = this
                        .session_cell_at(
                            &scroll_id,
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        )
                        .map(|(row, col, _)| (row, col));
                    this.terminal_scrolled(&scroll_id, lines, cell, event.modifiers.shift, cx);
                }
            }))
            .child(rows_col);

        let mut area = div()
            .relative()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0))
            .child(grid);

        if !term.screen().alternate_screen() && session.scrollback_len > 0 {
            let scrollback = session.scrollback_len;
            let rows = session.rows.max(1) as usize;
            let offset = term.scrollback_offset().min(scrollback);
            let thumb_frac = ((rows as f32) / (scrollback as f32 + rows as f32)).clamp(0.04, 1.0);
            let top_frac = (1.0 - offset as f32 / scrollback as f32) * (1.0 - thumb_frac);
            let bounds_map = self.terminal_scrollbar_bounds.clone();
            let sb_id = session.id.clone();
            let sb_click = session.id.clone();
            let scrollbar = div()
                .absolute()
                .top_0()
                .right_0()
                .w(px(12.0))
                .h_full()
                .child(
                    div()
                        .absolute()
                        .top(gpui::relative(top_frac))
                        .right(px(3.0))
                        .w(px(6.0))
                        .h(gpui::relative(thumb_frac))
                        .rounded_full()
                        .bg(rgb(theme.fg_dim))
                        .opacity(0.65),
                )
                .child(
                    canvas(
                        move |bounds, _, _| {
                            bounds_map.lock().insert(sb_id.clone(), bounds);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.begin_terminal_scrollbar(&sb_click, f32::from(event.position.y), cx);
                    }),
                );
            area = area.child(scrollbar);
        }

        if self.settings.suggestions_enabled && !session.suggestions.is_empty() {
            let (cursor_row, cursor_col) = term.screen().cursor_position();
            let cell_w = self.terminal_cell_width();
            let gutter = if gutter_shown {
                self.gutter_width()
            } else {
                0.0
            };
            let input_len = session.input_buffer.chars().count();
            let row_h = 22.0;
            let popup_h = session.suggestions.len() as f32 * row_h + 6.0;
            let grid_w = gutter + session.cols.max(1) as f32 * cell_w;
            let grid_h = session.rows.max(1) as f32 * line_h;
            let below = (cursor_row as f32 + 1.0) * line_h + 2.0;
            let above = cursor_row as f32 * line_h - popup_h - 2.0;
            let top = if below + popup_h <= grid_h {
                below
            } else {
                above.max(0.0)
            };
            let max_chars = session
                .suggestions
                .iter()
                .map(|candidate| candidate.command.chars().count())
                .max()
                .unwrap_or(0) as f32;
            let popup_w = (max_chars * font_size * 0.62 + 52.0)
                .clamp(200.0, 520.0)
                .min(grid_w.max(120.0));
            let left = (gutter + cursor_col as f32 * cell_w)
                .min((grid_w - popup_w - 6.0).max(0.0))
                .max(0.0);
            let mut popup = div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(popup_w))
                .flex()
                .flex_col()
                .p(px(2.0))
                .bg(rgb(theme.menu_bg))
                .border_1()
                .border_color(rgb(theme.menu_border))
                .rounded_sm()
                .shadow_lg()
                .text_size(px(12.0))
                .overflow_hidden();
            for (index, candidate) in session.suggestions.iter().enumerate() {
                let selected = index as i32 == session.suggestion_index;
                let command = candidate.command.as_str();
                let start_byte = command
                    .char_indices()
                    .nth(candidate.match_start)
                    .map(|(index, _)| index)
                    .unwrap_or(command.len());
                let end_byte = command
                    .char_indices()
                    .nth(candidate.match_start.saturating_add(input_len))
                    .map(|(index, _)| index)
                    .unwrap_or(command.len());
                let (before, rest) = command.split_at(start_byte);
                let (matched, after) = rest.split_at(end_byte.saturating_sub(start_byte));
                let sid = session.id.clone();
                let remove_sid = session.id.clone();
                popup = popup.child(
                    div()
                        .id(format!("term-suggestion-{}-{}", session.id, index))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .h(px(row_h))
                        .flex_shrink_0()
                        .px_2()
                        .rounded_sm()
                        .bg(rgb(if selected {
                            theme.bg_active
                        } else {
                            theme.menu_bg
                        }))
                        .text_color(rgb(theme.fg))
                        .cursor_pointer()
                        .hover(move |style| style.bg(rgb(theme.bg_hover)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.accept_suggestion(&sid, index, cx);
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_grow(1.0)
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .when(!before.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(rgb(theme.fg))
                                            .child(gpui::SharedString::from(before)),
                                    )
                                })
                                .when(!matched.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(rgb(theme.accent))
                                            .child(gpui::SharedString::from(matched)),
                                    )
                                })
                                .when(!after.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(rgb(theme.fg))
                                            .child(gpui::SharedString::from(after)),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id(format!("term-suggestion-remove-{}-{}", session.id, index))
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .justify_center()
                                .size(px(16.0))
                                .rounded_sm()
                                .text_color(rgb(theme.fg_faint))
                                .text_size(px(12.0))
                                .cursor_pointer()
                                .hover(move |style| {
                                    style.bg(rgb(theme.bg_hover)).text_color(rgb(theme.fg))
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.remove_suggestion(&remove_sid, index, cx);
                                    }),
                                )
                                .child("×"),
                        ),
                );
            }
            area = area.child(popup);
        }

        if !session.ime_preedit.is_empty() {
            let (cursor_row, cursor_col) = term.screen().cursor_position();
            let cell_w = self.terminal_cell_width();
            let gutter = if gutter_shown {
                self.gutter_width()
            } else {
                0.0
            };
            area = area.child(
                div()
                    .absolute()
                    .left(px(gutter + cursor_col as f32 * cell_w))
                    .top(px(cursor_row as f32 * line_h))
                    .px(px(1.0))
                    .bg(rgb(theme.bg_panel))
                    .border_b_1()
                    .border_color(rgb(theme.accent))
                    .text_color(rgb(theme.fg))
                    .text_size(px(font_size))
                    .whitespace_nowrap()
                    .when(is_active, |el| el.child(self.ime_terminal_caret_probe()))
                    .child(session.ime_preedit.clone()),
            );
        }

        if let Some(context) = term.current_context() {
            let label = context.label();
            if !label.is_empty() {
                let color = if context.is_elevated() {
                    theme.red
                } else {
                    match context.kind.as_str() {
                        "container" | "ssh" => theme.accent,
                        "command" => theme.yellow,
                        _ => theme.green,
                    }
                };
                let top = if session.transfer_notice.is_some() {
                    48.0
                } else {
                    10.0
                };
                area = area.child(
                    div()
                        .absolute()
                        .top(px(top))
                        .right(px(12.0))
                        .max_w(px(420.0))
                        .truncate()
                        .px(px(9.0))
                        .py(px(4.0))
                        .border_1()
                        .border_color(rgb(color))
                        .rounded(px(4.0))
                        .bg(rgb(theme.bg_panel))
                        .text_color(rgb(color))
                        .text_size(px(11.0))
                        .whitespace_nowrap()
                        .child(label),
                );
            }
        }

        if let Some(notice) = &session.transfer_notice {
            let (border, fg) = match notice.kind {
                crate::transfer::TransferNoticeKind::Active => (theme.accent, theme.fg),
                crate::transfer::TransferNoticeKind::Success => (theme.green, theme.green),
                crate::transfer::TransferNoticeKind::Error => (theme.red, theme.red),
            };
            area = area.child(
                div()
                    .absolute()
                    .top(px(10.0))
                    .right(px(12.0))
                    .max_w(px(520.0))
                    .overflow_hidden()
                    .px(px(11.0))
                    .py(px(7.0))
                    .border_1()
                    .border_color(rgb(border))
                    .rounded(px(5.0))
                    .bg(rgb(theme.bg_panel))
                    .text_color(rgb(fg))
                    .text_size(px(11.0))
                    .whitespace_nowrap()
                    .child(notice.message.clone()),
            );
        }

        if let Some(message) = &session.message
            && matches!(
                session.state,
                crate::state::ConnState::Closed
                    | crate::state::ConnState::Error
                    | crate::state::ConnState::Connecting
            )
        {
            area = area.child(
                div()
                    .absolute()
                    .bottom(px(6.0))
                    .left(px(8.0))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(theme.bg_panel))
                    .border_1()
                    .border_color(rgb(if session.state == crate::state::ConnState::Error {
                        theme.red
                    } else {
                        theme.border
                    }))
                    .text_color(rgb(theme.fg_dim))
                    .text_size(px(11.0))
                    .child(self.error_text(message)),
            );
        }
        if session.profile.kind == SessionKind::Ssh
            && session.state == crate::state::ConnState::Closed
        {
            area = area.child(
                div()
                    .absolute()
                    .top(px(6.0))
                    .right(px(8.0))
                    .flex()
                    .flex_row()
                    .gap_1()
                    .child(
                        ui_button(self.tr("Reconnect Session"), theme).clickable(cx.listener({
                            let id = session.id.clone();
                            move |this, _, _, cx| this.reconnect_session(&id, cx)
                        })),
                    ),
            );
        }
        area.into_any_element()
    }

    /// Terminal surface colour: translucent over a background image so the
    /// configured opacity reveals the picture, opaque otherwise.
    fn terminal_background(&self, theme: Theme) -> gpui::Rgba {
        if self.background_image_path.is_some() {
            let alpha = ((self.settings.background_opacity as f32 / 100.0) * 255.0).round() as u32;
            rgba((theme.term_bg << 8) | alpha)
        } else {
            rgb(theme.term_bg)
        }
    }

    /// Width the gutter column occupies in front of the text grid; the cell
    /// has 4px padding on each side, then the time and line columns.
    pub fn gutter_width(&self) -> f32 {
        let mut width = 8.0;
        if self.settings.show_timestamps {
            width += 66.0;
        }
        if self.settings.show_line_numbers {
            width += 34.0;
        }
        if self.settings.show_timestamps || self.settings.show_line_numbers {
            width
        } else {
            0.0
        }
    }

    fn render_gutter_cell(
        &self,
        term: &crate::terminal::TerminalView,
        abs_row: usize,
        theme: Theme,
        line_h: f32,
        times: &mut std::collections::HashMap<i64, gpui::SharedString>,
    ) -> Option<gpui::Div> {
        if !self.settings.show_line_numbers && !self.settings.show_timestamps {
            return None;
        }
        let gutter_bg = if self.background_image_path.is_some() {
            rgba(0x00000000)
        } else {
            rgb(theme.bg_panel)
        };
        let mut cell = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .h(px(line_h))
            .line_height(px(line_h))
            .px_1()
            .bg(gutter_bg)
            .text_color(rgb(theme.fg_faint))
            .text_size(px((self.settings.font_size * 0.8).max(8.0)));
        if self.settings.show_timestamps {
            let stamp = term
                .line_time(abs_row)
                .map(|millis| {
                    times
                        .entry(millis)
                        .or_insert_with(|| {
                            chrono::DateTime::from_timestamp_millis(millis)
                                .map(|time| {
                                    time.with_timezone(&chrono::Local)
                                        .format("[%H:%M:%S%.3f]")
                                        .to_string()
                                })
                                .unwrap_or_default()
                                .into()
                        })
                        .clone()
                })
                .unwrap_or_default();
            cell = cell.child(div().w(px(66.0)).child(stamp));
        }
        if self.settings.show_line_numbers {
            cell = cell.child(
                div()
                    .w(px(34.0))
                    .text_right()
                    .child(format!("{}", abs_row + 1)),
            );
        }
        Some(cell)
    }

    fn render_find_button(
        &self,
        label: &'static str,
        active: bool,
        tooltip: String,
        theme: Theme,
        cx: &mut Context<Self>,
        button: FindButton,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(crate::ui::next_click_id())
            .flex_shrink_0()
            .size(px(22.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .border_1()
            .border_color(rgb(if active { theme.accent } else { theme.border }))
            .bg(rgb(if active {
                theme.accent_soft
            } else {
                theme.bg_field
            }))
            .text_color(rgb(if active { theme.fg } else { theme.fg_dim }))
            .text_size(px(11.0))
            .cursor_pointer()
            .tooltip(crate::ui::tip(tooltip, theme))
            .hover(move |style| style.bg(rgb(theme.bg_hover)))
            .child(label)
            .clickable(cx.listener(move |this, _, _, cx| match button {
                FindButton::Toggle(toggle) => this.toggle_find_option(toggle, cx),
                FindButton::InSelection => this.toggle_find_in_selection(cx),
                FindButton::Prev => this.find_step(false, cx),
                FindButton::Next => this.find_step(true, cx),
                FindButton::Close => this.close_find(cx),
            }))
    }

    pub fn render_find_overlay(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::Div {
        let query = &self.find.query;
        let query_focused = self.focus_kind == FocusKind::Find;
        let (before, preedit, after) = self.field_parts(&query.value, query.cursor, query_focused);
        let has_preedit = !preedit.is_empty();
        let error = self.find.error.as_deref();
        let status = if let Some(notice) = self.find.notice {
            (self.tr(notice).to_string(), true)
        } else if error.is_some() {
            (self.tr("Invalid regex").to_string(), true)
        } else if !self.find.applied.is_empty() {
            if self.find.match_count == 0 {
                (self.tr("No results").to_string(), true)
            } else {
                let total = if self.find.match_count >= crate::find::SEARCH_HIGHLIGHT_LIMIT {
                    format!("{}+", crate::find::SEARCH_HIGHLIGHT_LIMIT)
                } else {
                    self.find.match_count.to_string()
                };
                let text = if self.find.active >= 0 {
                    format!("{}/{}", self.find.active + 1, total)
                } else {
                    total
                };
                (text, false)
            }
        } else {
            (String::new(), false)
        };
        let options = self.find.options;
        let field_border = if error.is_some() {
            theme.red
        } else {
            theme.border
        };
        let overlay_w = 430.0f32.min((self.window_size.0 - 24.0).max(160.0));
        let max_h = (self.window_size.1 - crate::state::MENU_H - 20.0).max(48.0);
        div()
            .absolute()
            .top(px(crate::state::MENU_H + 8.0))
            .right(px(12.0))
            .w(px(overlay_w))
            .max_h(px(max_h))
            .overflow_hidden()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1()
            .p_1()
            .rounded(px(6.0))
            .bg(rgb(theme.menu_bg))
            .border_1()
            .border_color(rgb(if error.is_some() {
                theme.red
            } else {
                theme.border_strong
            }))
            .shadow_lg()
            .text_size(px(12.0))
            .text_color(rgb(theme.fg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.focus_kind = FocusKind::Find;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_grow(1.0)
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded(px(6.0))
                    .bg(rgb(theme.bg_field))
                    .border_1()
                    .border_color(rgb(field_border))
                    .whitespace_nowrap()
                    .child(before)
                    .when(has_preedit, |el| {
                        el.child(
                            div()
                                .text_color(rgb(theme.accent))
                                .underline()
                                .child(preedit),
                        )
                    })
                    .child(
                        div()
                            .w(px(1.0))
                            .h(px(14.0))
                            .bg(rgb(theme.accent))
                            .when(query_focused, |el| el.child(self.ime_caret_probe()))
                            .child(" "),
                    )
                    .child(after)
                    .when(query.value.is_empty() && !has_preedit, |el| {
                        el.child(
                            div()
                                .text_color(rgb(theme.fg_faint))
                                .child(self.tr("Find in buffer")),
                        )
                    })
                    .child(self.render_find_button(
                        "Aa",
                        options.case_sensitive,
                        format!("{} (Alt+C)", self.tr("Match Case")),
                        theme,
                        cx,
                        FindButton::Toggle(FindToggle::CaseSensitive),
                    ))
                    .child(self.render_find_button(
                        "W",
                        options.whole_word,
                        format!("{} (Alt+W)", self.tr("Match Whole Word")),
                        theme,
                        cx,
                        FindButton::Toggle(FindToggle::WholeWord),
                    ))
                    .child(self.render_find_button(
                        ".*",
                        options.regex,
                        format!("{} (Alt+R)", self.tr("Use Regular Expression")),
                        theme,
                        cx,
                        FindButton::Toggle(FindToggle::Regex),
                    )),
            )
            .child(
                div()
                    .min_w(px(56.0))
                    .px_1()
                    .text_center()
                    .text_size(px(11.0))
                    .text_color(rgb(if status.1 { theme.red } else { theme.fg_dim }))
                    .child(status.0),
            )
            .child(self.render_find_button(
                "↑",
                false,
                format!("{} (Shift+Enter)", self.tr("Previous match")),
                theme,
                cx,
                FindButton::Prev,
            ))
            .child(self.render_find_button(
                "↓",
                false,
                format!("{} (Enter)", self.tr("Next match")),
                theme,
                cx,
                FindButton::Next,
            ))
            .child(self.render_find_button(
                "▣",
                self.find.in_selection,
                format!("{} (Alt+L)", self.tr("Find in Selection")),
                theme,
                cx,
                FindButton::InSelection,
            ))
            .child(self.render_find_button(
                "×",
                false,
                format!("{} (Esc)", self.tr("Close search")),
                theme,
                cx,
                FindButton::Close,
            ))
    }
}

#[derive(Clone, Copy)]
enum FindButton {
    Toggle(FindToggle),
    InSelection,
    Prev,
    Next,
    Close,
}

type TmuxDivider = (
    String,
    crate::tmux_protocol::TmuxDirection,
    (f32, f32, f32, f32),
);

/// One divider per internal split: the pane on its right or below, the split
/// direction and the bar's rectangle as fractions of the root layout.
fn tmux_dividers(root: &crate::tmux_protocol::TmuxLayout) -> Vec<TmuxDivider> {
    fn walk(
        node: &crate::tmux_protocol::TmuxLayout,
        root: &crate::tmux_protocol::TmuxLayout,
        out: &mut Vec<TmuxDivider>,
    ) {
        let Some(direction) = node.direction else {
            return;
        };
        let cols = root.cols.max(1) as f32;
        let rows = root.rows.max(1) as f32;
        for (index, child) in node.children.iter().enumerate() {
            walk(child, root, out);
            if index + 1 == node.children.len() {
                continue;
            }
            let Some(pane) = crate::tmux_protocol::tmux_leaves(child)
                .first()
                .and_then(|leaf| leaf.pane.clone())
            else {
                continue;
            };
            let rect = match direction {
                crate::tmux_protocol::TmuxDirection::Row => (
                    (child.x + child.cols) as f32 / cols,
                    node.y as f32 / rows,
                    1.0 / cols,
                    node.rows as f32 / rows,
                ),
                crate::tmux_protocol::TmuxDirection::Column => (
                    node.x as f32 / cols,
                    (child.y + child.rows) as f32 / rows,
                    node.cols as f32 / cols,
                    1.0 / rows,
                ),
            };
            out.push((pane, direction, rect));
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particle_frames_stay_in_their_animation_bounds() {
        let particle = &TAB_PARTICLES[0];
        let start = running_particle(particle, 0.0);
        assert!(start.opacity.abs() < 0.001);
        assert!((start.scale - 0.7).abs() < 0.001);
        let mid = running_particle(particle, 0.4);
        assert!(mid.opacity > 0.5);
        assert!(mid.dy > 0.0);

        assert!(finish_particle(particle, -10.0).is_none());
        let burst = finish_particle(particle, 680.0 * 0.24).expect("burst frame");
        assert!((burst.opacity - 1.0).abs() < 0.001);
        let end = finish_particle(particle, 680.0).expect("last frame");
        assert!(end.opacity.abs() < 0.001);
        assert!(finish_particle(particle, 690.0).is_none());
    }

    #[test]
    fn completion_tint_blends_session_color_into_panel() {
        assert_eq!(blend_rgb(0x101010, 0xff0000, 0.12), 0x2d0e0e);
        assert_eq!(blend_rgb(0xabcdef, 0xabcdef, 0.12), 0xabcdef);
    }
}
