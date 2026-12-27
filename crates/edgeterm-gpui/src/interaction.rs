//! Pointer interaction state for draggable dock panels, panel splitters and
//! workspace pane splitters.

use std::time::Duration;

use gpui::Context;

use crate::panel_dock::{DockSlot, MIN_PANEL_PX, PanelName};
use crate::layout::{MIN_PANE_PX, SPLITTER_PX};
use crate::settings::{
    BOTTOM_MIN, BOTTOM_MIN_SENDER, SENDER_COMPACT_H, SIDEBAR_MIN,
};
use crate::state::{
    ContextAction, ContextItem, ContextMenu, DockDrag, EdgeTermApp, MENU_H, PanelDropTarget,
    SplitDir, TabDrag, TabDropTarget, TabDropZone,
};

impl EdgeTermApp {
    pub fn begin_panel_drag(&mut self, panel: PanelName, x: f32, y: f32, cx: &mut Context<Self>) {
        self.drag = Some(DockDrag::PanelMove {
            panel,
            start_x: x,
            start_y: y,
            active: false,
            target: None,
        });
        cx.notify();
    }

    pub fn begin_panel_size_drag(
        &mut self,
        dock: DockSlot,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let start = if dock == DockSlot::Bottom { y } else { x };
        let start_size = match dock {
            DockSlot::Left | DockSlot::Right => self.sidebar_width_px(dock),
            DockSlot::Bottom => self.bottom_dock_height(),
        };
        self.drag = Some(DockDrag::PanelSize {
            dock,
            start,
            start_size,
        });
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin_pane_split_drag(
        &mut self,
        path: Vec<usize>,
        index: usize,
        direction: SplitDir,
        x: f32,
        y: f32,
        extent: f32,
        start_sizes: Vec<f32>,
        cx: &mut Context<Self>,
    ) {
        self.drag = Some(DockDrag::PaneSplit {
            path,
            index,
            direction,
            start: if direction == SplitDir::Row { x } else { y },
            start_sizes,
            extent: extent.max(1.0),
        });
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin_panel_slot_drag(
        &mut self,
        dock: DockSlot,
        a: PanelName,
        b: PanelName,
        x: f32,
        y: f32,
        extent: f32,
        total_weight: f32,
        cx: &mut Context<Self>,
    ) {
        let start_a = self.panel_weight(a);
        let start_b = self.panel_weight(b);
        self.drag = Some(DockDrag::PanelSlotSize {
            start: if dock == DockSlot::Bottom { x } else { y },
            start_a,
            start_b,
            total_weight,
            extent: extent.max(1.0),
            a,
            b,
        });
        cx.notify();
    }

    pub fn panel_weight(&self, panel: PanelName) -> f32 {
        self.panel_weights.get(&panel).copied().unwrap_or(1.0)
    }

    pub fn drag_mouse_move(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.clone() else {
            return;
        };
        match drag {
            DockDrag::PaneSplit {
                path,
                index,
                direction,
                start,
                start_sizes,
                extent,
            } => {
                if index + 1 >= start_sizes.len() {
                    return;
                }
                let pos = if direction == SplitDir::Row { x } else { y };
                // A pane never gets smaller than MIN_PANE_PX along the split axis.
                let min = (MIN_PANE_PX / extent).min(0.5);
                let low = min - start_sizes[index];
                let high = start_sizes[index + 1] - min;
                if low > high {
                    return;
                }
                let delta = ((pos - start) / extent).clamp(low, high);
                let mut sizes = start_sizes.clone();
                sizes[index] += delta;
                sizes[index + 1] -= delta;
                if self.layout.set_split_sizes(&path, &sizes) {
                    // PTY/tmux resizes are expensive and must not run on every
                    // mouse move; the layout repaints live and the terminal
                    // grids catch up once when the drag ends.
                    cx.notify();
                }
            }
            DockDrag::PanelSize {
                dock,
                start,
                start_size,
            } => {
                let mut changed = false;
                match dock {
                    DockSlot::Left => {
                        let max = self.sidebar_max_width().max(SIDEBAR_MIN);
                        let next = (start_size + (x - start)).clamp(SIDEBAR_MIN, max);
                        if (next - self.settings.sidebar_width).abs() > 0.01 {
                            self.settings.sidebar_width = next;
                            changed = true;
                        }
                    }
                    DockSlot::Right => {
                        let max = self.sidebar_max_width().max(SIDEBAR_MIN);
                        let next = (start_size - (x - start)).clamp(SIDEBAR_MIN, max);
                        if (next - self.settings.right_sidebar_width).abs() > 0.01 {
                            self.settings.right_sidebar_width = next;
                            changed = true;
                        }
                    }
                    DockSlot::Bottom => {
                        let max = self.bottom_drag_max();
                        if start_size <= SENDER_COMPACT_H + 0.5 {
                            // Dragging the compact bar upwards expands it and
                            // enters the 120–600 range; dragging down does nothing.
                            if y < start - 2.0 {
                                self.settings.sender_collapsed = false;
                                self.settings.bottom_height = (BOTTOM_MIN_SENDER + (start - y))
                                    .clamp(BOTTOM_MIN_SENDER, max.max(BOTTOM_MIN_SENDER));
                                changed = true;
                            }
                        } else {
                            let min = if self.sender_compact() {
                                BOTTOM_MIN_SENDER
                            } else {
                                BOTTOM_MIN
                            };
                            let next = (start_size + (start - y)).clamp(min, max.max(min));
                            if (next - self.settings.bottom_height).abs() > 0.01 {
                                self.settings.bottom_height = next;
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    cx.notify();
                }
            }
            DockDrag::PanelSlotSize {
                start,
                start_a,
                start_b,
                total_weight,
                extent,
                a,
                b,
            } => {
                let per_weight = (extent / total_weight.max(0.001)).max(0.001);
                let min = MIN_PANEL_PX / per_weight;
                let pos = if self.settings.dock_of(a) == DockSlot::Bottom {
                    x
                } else {
                    y
                };
                let raw = (pos - start) / per_weight;
                let low = min - start_a;
                let high = start_b - min;
                if low <= high {
                    let change = raw.clamp(low, high);
                    let wa = (start_a + change).max(0.05);
                    let wb = (start_b - change).max(0.05);
                    self.panel_weights.insert(a, wa);
                    self.panel_weights.insert(b, wb);
                    cx.notify();
                }
            }
            DockDrag::PanelMove {
                panel,
                start_x,
                start_y,
                active,
                target,
            } => {
                let active =
                    active || ((x - start_x).powi(2) + (y - start_y).powi(2)).sqrt() >= 4.0;
                let target = if active {
                    self.panel_drop_target(panel, x, y)
                } else {
                    target
                };
                self.drag = Some(DockDrag::PanelMove {
                    panel,
                    start_x,
                    start_y,
                    active,
                    target,
                });
                cx.notify();
            }
        }
    }

    pub fn drag_mouse_up(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        match drag {
            DockDrag::PanelSize { .. } => {
                let _ = self.settings.save();
                self.refresh_terminal_sizes(cx);
            }
            DockDrag::PanelMove {
                panel,
                active,
                target,
                ..
            } => {
                if active && let Some(target) = target {
                    self.move_panel_to_dock(panel, target.dock, target.before, cx);
                }
            }
            DockDrag::PaneSplit { .. } | DockDrag::PanelSlotSize { .. } => {
                self.refresh_terminal_sizes(cx);
            }
        }
        cx.notify();
    }

    pub fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            cx.notify();
        }
    }

    /// The dock and insertion point a dragged panel would land on at (x, y),
    /// plus the preview rectangle. Mirrors PanelDocks.tsx.
    fn panel_drop_target(&self, panel: PanelName, x: f32, y: f32) -> Option<PanelDropTarget> {
        let (w, h) = self.app_body_pixels();
        let body_bottom = MENU_H + h;
        if x < 0.0 || x >= w || y < MENU_H || y >= body_bottom {
            return None;
        }
        let left_w = if !self.dock_panels(DockSlot::Left).is_empty() {
            self.sidebar_width_px(DockSlot::Left)
        } else {
            0.0
        };
        let right_w = if !self.dock_panels(DockSlot::Right).is_empty() {
            self.sidebar_width_px(DockSlot::Right)
        } else {
            0.0
        };
        let bottom_h = if !self.dock_panels(DockSlot::Bottom).is_empty() {
            self.bottom_dock_height()
        } else {
            0.0
        };
        let dock_rects = [
            (DockSlot::Left, (0.0, MENU_H, left_w, h), left_w > 0.0),
            (
                DockSlot::Right,
                (w - right_w, MENU_H, right_w, h),
                right_w > 0.0,
            ),
            (
                DockSlot::Bottom,
                (0.0, body_bottom - bottom_h, w, bottom_h),
                bottom_h > 0.0,
            ),
        ];
        for (dock, rect, present) in dock_rects {
            if present && x >= rect.0 && x < rect.0 + rect.2 && y >= rect.1 && y < rect.1 + rect.3 {
                return Some(self.target_in_dock(dock, panel, rect, x, y));
            }
        }

        // Over the workspace: the nearest edge wins if within a 25% band.
        let mut distances = [
            (DockSlot::Left, x / w.max(1.0)),
            (DockSlot::Right, (w - x) / w.max(1.0)),
            (DockSlot::Bottom, (body_bottom - y) / h.max(1.0)),
        ];
        distances.sort_by(|a, b| a.1.total_cmp(&b.1));
        let (dock, distance) = distances[0];
        if distance > 0.25 {
            return None;
        }
        for (slot, rect, present) in dock_rects {
            if slot == dock && present {
                let mut target = self.target_in_dock(dock, panel, rect, x, y);
                // Dropped beside the dock rather than on a slot: append.
                target.before = None;
                return Some(target);
            }
        }
        // Preview where a newly shown dock would appear.
        let gap = |size: f32| if size > 0.0 { SPLITTER_PX } else { 0.0 };
        let main_x = left_w + gap(left_w);
        let main_w = (w - left_w - right_w - gap(left_w) - gap(right_w)).max(1.0);
        let main_h = (h - bottom_h - gap(bottom_h)).max(1.0);
        let preview_w = 240.0f32.min(main_w * 0.3);
        let preview_h = 180.0f32.min(h * 0.35);
        let area = match dock {
            DockSlot::Left => (main_x, MENU_H, preview_w, main_h),
            DockSlot::Right => (main_x + main_w - preview_w, MENU_H, preview_w, main_h),
            DockSlot::Bottom => (0.0, body_bottom - preview_h, w, preview_h),
        };
        Some(PanelDropTarget {
            dock,
            before: None,
            area,
            line: None,
        })
    }

    fn target_in_dock(
        &self,
        dock: DockSlot,
        panel: PanelName,
        rect: (f32, f32, f32, f32),
        x: f32,
        y: f32,
    ) -> PanelDropTarget {
        let side = dock != DockSlot::Bottom;
        let panels = self.dock_panels(dock);
        let slots: Vec<PanelName> = panels
            .iter()
            .copied()
            .filter(|name| *name != panel)
            .collect();
        let bounds = self.dock_slot_bounds.lock();
        // Where each slot actually sits this frame, so the midpoint is the
        // pane's real center rather than an equal share of the dock.
        let measured = |slot: &PanelName| -> Option<(f32, f32, f32, f32)> {
            bounds.get(&(dock, *slot)).map(|b| {
                (
                    f32::from(b.origin.x),
                    f32::from(b.origin.y),
                    f32::from(b.size.width),
                    f32::from(b.size.height),
                )
            })
        };
        let mut before = None;
        let mut edge = if side { rect.1 + rect.3 } else { rect.0 + rect.2 };
        if !slots.is_empty() {
            let count = panels.len().max(1) as f32;
            let extent = if side { rect.3 } else { rect.2 };
            let origin = if side { rect.1 } else { rect.0 };
            let step = extent / count;
            let pos = if side { y } else { x };
            for (index, slot) in panels.iter().enumerate() {
                if *slot == panel {
                    continue;
                }
                let (mid, lead) = match measured(slot) {
                    Some((_bx, by, _bw, bh)) if side => (by + bh / 2.0, by),
                    Some((bx, _, bw, _)) => (bx + bw / 2.0, bx),
                    None => (
                        origin + step * (index as f32 + 0.5),
                        origin + step * index as f32,
                    ),
                };
                if pos < mid {
                    before = Some(*slot);
                    edge = lead;
                    break;
                }
            }
        }
        drop(bounds);
        let line = if slots.is_empty() {
            None
        } else if side {
            Some((rect.0, edge - 1.0, rect.2, 3.0))
        } else {
            Some((edge - 1.0, rect.1, 3.0, rect.3))
        };
        PanelDropTarget {
            dock,
            before,
            area: rect,
            line,
        }
    }

    // --- tab strip scrolling ------------------------------------------------

    fn tab_strip_widths(&self, pane_id: &str) -> (f32, f32, f32) {
        let outer_w = self
            .tab_strip_bounds
            .lock()
            .get(pane_id)
            .map(|b| f32::from(b.size.width))
            .unwrap_or(0.0);
        let actions_w = self
            .tab_actions_bounds
            .lock()
            .get(pane_id)
            .map(|b| f32::from(b.size.width))
            .unwrap_or(0.0);
        let view_w = self
            .tab_view_bounds
            .lock()
            .get(pane_id)
            .map(|b| f32::from(b.size.width))
            .unwrap_or(0.0);
        let content_w = self
            .tab_content_bounds
            .lock()
            .get(pane_id)
            .map(|b| f32::from(b.size.width))
            .unwrap_or(0.0);
        let fit_w = if outer_w > 0.0 && actions_w > 0.0 {
            (outer_w - actions_w).max(0.0)
        } else {
            view_w
        };
        (fit_w, view_w, content_w)
    }

    /// Returns the current horizontal scroll offset and whether tabs are hidden on the left/right.
    pub fn tab_strip_scroll_state(&self, pane_id: &str) -> (f32, bool, bool) {
        let (fit_w, view_w, content_w) = self.tab_strip_widths(pane_id);
        let overflowing = content_w > fit_w + 0.5;
        let max = if overflowing {
            (content_w - view_w).max(0.0)
        } else {
            0.0
        };
        let scroll = self
            .tab_scroll
            .get(pane_id)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, max);
        let left = overflowing && scroll > 0.5;
        let right = overflowing && scroll < max - 0.5;
        (scroll, left, right)
    }

    fn tab_strip_max_scroll(&self, pane_id: &str) -> f32 {
        let (fit_w, view_w, content_w) = self.tab_strip_widths(pane_id);
        if content_w > fit_w + 0.5 {
            (content_w - view_w).max(0.0)
        } else {
            0.0
        }
    }

    pub fn scroll_tab_strip_by(&mut self, pane_id: &str, delta: f32, cx: &mut Context<Self>) {
        let max = self.tab_strip_max_scroll(pane_id);
        let current = self
            .tab_scroll
            .get(pane_id)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, max);
        self.set_tab_scroll(pane_id, current + delta, cx);
    }

    /// Left/right scroll buttons: brings one clipped tab fully into view at a time.
    pub fn scroll_tab_strip_by_tab(
        &mut self,
        pane_id: &str,
        direction: i32,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.tab_view_bounds.lock().get(pane_id).copied() else {
            return;
        };
        let view_left = f32::from(view.left());
        let view_right = f32::from(view.right());
        let tabs = self
            .panes
            .get(pane_id)
            .map(|pane| pane.tabs.clone())
            .unwrap_or_default();
        let bounds = self.tab_bounds.lock();
        let pad = 4.0;
        let delta = if direction < 0 {
            let mut delta = 0.0;
            for tab in &tabs {
                if let Some(rect) = bounds.get(tab) {
                    let left = f32::from(rect.left());
                    if left < view_left - 1.0 {
                        delta = left - (view_left + pad);
                    }
                }
            }
            delta
        } else {
            let mut delta = 0.0;
            for tab in &tabs {
                if let Some(rect) = bounds.get(tab) {
                    let right = f32::from(rect.right());
                    if right > view_right + 1.0 {
                        delta = right - (view_right - pad);
                        break;
                    }
                }
            }
            delta
        };
        drop(bounds);
        if delta.abs() > 0.01 {
            let max = self.tab_strip_max_scroll(pane_id);
            let current = self
                .tab_scroll
                .get(pane_id)
                .copied()
                .unwrap_or(0.0)
                .clamp(0.0, max);
            self.set_tab_scroll(pane_id, current + delta, cx);
        }
    }

    fn set_tab_scroll(&mut self, pane_id: &str, value: f32, cx: &mut Context<Self>) {
        let max = self.tab_strip_max_scroll(pane_id);
        let next = value.clamp(0.0, max);
        let changed = self
            .tab_scroll
            .get(pane_id)
            .map(|current| (current - next).abs() > 0.01)
            .unwrap_or(next > 0.0);
        if changed {
            self.tab_scroll.insert(pane_id.to_string(), next);
            cx.notify();
        }
    }

    /// Scrolls the given tab into view; called after switching, creating, or closing tabs.
    pub fn reveal_tab(&mut self, pane_id: &str, tab_id: &str, cx: &mut Context<Self>) {
        if self.tab_view_bounds.lock().get(pane_id).is_none() {
            return;
        }
        if self.tab_bounds.lock().get(tab_id).is_none() {
            // A newly created tab's bounds are only available after the next layout frame.
            let pane = pane_id.to_string();
            let tab = tab_id.to_string();
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(32))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.reveal_tab_measured(&pane, &tab, cx);
                });
            })
            .detach();
            return;
        }
        self.reveal_tab_measured(pane_id, tab_id, cx);
    }

    fn reveal_tab_measured(&mut self, pane_id: &str, tab_id: &str, cx: &mut Context<Self>) {
        let Some(view) = self.tab_view_bounds.lock().get(pane_id).copied() else {
            return;
        };
        let max = self.tab_strip_max_scroll(pane_id);
        let current = self
            .tab_scroll
            .get(pane_id)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, max);
        let Some(rect) = self.tab_bounds.lock().get(tab_id).copied() else {
            // Still unmeasured: scroll to the end, where new tabs are usually appended.
            self.set_tab_scroll(pane_id, max, cx);
            return;
        };
        let view_left = f32::from(view.left());
        let view_right = f32::from(view.right());
        let left = f32::from(rect.left());
        let right = f32::from(rect.right());
        let pad = 4.0;
        let next = if left < view_left + pad {
            current + (left - (view_left + pad))
        } else if right > view_right - pad {
            current + (right - (view_right - pad))
        } else {
            current
        };
        self.set_tab_scroll(pane_id, next, cx);
    }

    fn start_tab_edge_scroll(&mut self, cx: &mut Context<Self>) {
        self.tab_edge_scroll_running = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep = this
                    .update(cx, |this, cx| this.tab_edge_scroll_tick(cx))
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
            let _ = this.update(cx, |this, _| {
                this.tab_edge_scroll_running = false;
            });
        })
        .detach();
    }

    fn tab_edge_scroll_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.tab_drag.clone() else {
            return false;
        };
        if !drag.active {
            return false;
        }
        let pane_id = drag.from_pane.clone();
        let Some(view) = self.tab_view_bounds.lock().get(&pane_id).copied() else {
            return true;
        };
        let left = f32::from(view.left());
        let right = f32::from(view.right());
        let delta = if drag.x < left + 32.0 {
            -6.0
        } else if drag.x > right - 32.0 {
            6.0
        } else {
            0.0
        };
        if delta != 0.0 {
            self.scroll_tab_strip_by(&pane_id, delta, cx);
            self.tab_drag_mouse_move(drag.x, drag.y, cx);
        }
        true
    }

    // --- tab dragging -------------------------------------------------------

    pub fn begin_tab_drag(
        &mut self,
        tab_id: &str,
        pane_id: &str,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let grab_x = self
            .tab_bounds
            .lock()
            .get(tab_id)
            .map(|bounds| (x - f32::from(bounds.left())).max(0.0))
            .unwrap_or(0.0);
        self.tab_drag = Some(TabDrag {
            tab_id: tab_id.to_string(),
            from_pane: pane_id.to_string(),
            start_x: x,
            start_y: y,
            grab_x,
            x,
            y,
            active: false,
            target: None,
        });
        cx.notify();
    }

    pub fn tab_drag_mouse_move(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(mut drag) = self.tab_drag.clone() else {
            return;
        };
        drag.x = x;
        drag.y = y;
        if !drag.active {
            let travelled = ((x - drag.start_x).powi(2) + (y - drag.start_y).powi(2)).sqrt();
            if travelled < 4.0 {
                return;
            }
            drag.active = true;
        }
        let target = self.tab_drop_target_at(&drag.from_pane, x, y);
        let target_changed = drag.target != target;
        drag.target = target;
        let mut reordered = false;
        if drag.target.is_none()
            && let Some(index) = self.tab_slot_index(&drag.tab_id, x - drag.grab_x)
        {
            let before = self
                .sessions
                .get(&drag.tab_id)
                .and_then(|session| self.panes.get(&session.pane_id))
                .map(|pane| pane.tabs.clone());
            self.move_tab(&drag.tab_id, index, cx);
            let after = self
                .sessions
                .get(&drag.tab_id)
                .and_then(|session| self.panes.get(&session.pane_id))
                .map(|pane| pane.tabs.clone());
            reordered = before != after;
        }
        self.tab_drag = Some(drag);
        if self.tab_drag.as_ref().is_some_and(|drag| drag.active) && !self.tab_edge_scroll_running {
            self.start_tab_edge_scroll(cx);
        }
        if target_changed || reordered {
            cx.notify();
        }
    }

    pub fn tab_drag_mouse_up(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.tab_drag.take() else {
            return;
        };
        if drag.active
            && let Some(target) = drag.target
        {
            if let Some(side) = target.zone.split_side() {
                self.split_pane_with_tab(&target.pane_id, side, &drag.tab_id, cx);
            } else {
                let index = match target.zone {
                    TabDropZone::Strip { index } => index,
                    _ => usize::MAX,
                };
                self.move_tab_to_pane(&drag.tab_id, &target.pane_id, index, cx);
            }
        }
        cx.notify();
    }

    pub fn cancel_tab_drag(&mut self, cx: &mut Context<Self>) {
        if self.tab_drag.take().is_some() {
            cx.notify();
        }
    }

    fn tab_slot_index(&self, dragged_id: &str, left_x: f32) -> Option<usize> {
        let pane_id = self.sessions.get(dragged_id)?.pane_id.clone();
        let pane = self.panes.get(&pane_id)?;
        let bounds = self.tab_bounds.lock();
        let width = bounds
            .get(dragged_id)
            .map(|b| f32::from(b.right()) - f32::from(b.left()))
            .unwrap_or(120.0);
        let centre = left_x + width / 2.0;
        let mut index = 0;
        for other in pane.tabs.iter().filter(|id| id.as_str() != dragged_id) {
            let Some(rect) = bounds.get(other) else {
                continue;
            };
            let mid = (f32::from(rect.left()) + f32::from(rect.right())) / 2.0;
            if centre > mid {
                index += 1;
            }
        }
        Some(index)
    }

    fn tab_drop_target_at(&self, own_pane: &str, x: f32, y: f32) -> Option<TabDropTarget> {
        let pane_ids = self.layout.pane_ids();
        {
            let strips = self.tab_strip_bounds.lock();
            for pane_id in &pane_ids {
                let Some(rect) = strips.get(pane_id) else {
                    continue;
                };
                let left = f32::from(rect.left());
                let right = f32::from(rect.right());
                let top = f32::from(rect.top());
                let bottom = f32::from(rect.bottom());
                if x >= left && x <= right && y >= top && y <= bottom {
                    if pane_id == own_pane {
                        return None;
                    }
                    let tabs = self
                        .panes
                        .get(pane_id)
                        .map(|pane| pane.tabs.clone())
                        .unwrap_or_default();
                    let bounds = self.tab_bounds.lock();
                    let mut index = 0;
                    for tab in &tabs {
                        if let Some(rect) = bounds.get(tab) {
                            let mid = (f32::from(rect.left()) + f32::from(rect.right())) / 2.0;
                            if x > mid {
                                index += 1;
                            } else {
                                break;
                            }
                        }
                    }
                    return Some(TabDropTarget {
                        pane_id: pane_id.clone(),
                        zone: TabDropZone::Strip { index },
                    });
                }
            }
        }
        let panes = self.pane_bounds.lock();
        for pane_id in &pane_ids {
            let Some(rect) = panes.get(pane_id) else {
                continue;
            };
            let left = f32::from(rect.left());
            let right = f32::from(rect.right());
            let top = f32::from(rect.top());
            let bottom = f32::from(rect.bottom());
            let width = right - left;
            let height = bottom - top;
            if width <= 0.0 || height <= 0.0 {
                continue;
            }
            if x < left || x > right || y < top || y > bottom {
                continue;
            }
            let px = (x - left) / width;
            let py = (y - top) / height;
            let nearest = px.min(1.0 - px).min(py).min(1.0 - py);
            if nearest > 0.25 {
                if pane_id == own_pane {
                    return None;
                }
                return Some(TabDropTarget {
                    pane_id: pane_id.clone(),
                    zone: TabDropZone::Center,
                });
            }
            let zone = if nearest == px {
                TabDropZone::Left
            } else if nearest == 1.0 - px {
                TabDropZone::Right
            } else if nearest == py {
                TabDropZone::Up
            } else {
                TabDropZone::Down
            };
            return Some(TabDropTarget {
                pane_id: pane_id.clone(),
                zone,
            });
        }
        None
    }

    pub fn panel_header_context_menu(
        &mut self,
        panel: PanelName,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let current = self.settings.dock_of(panel);
        let mut items = Vec::new();
        for dock in DockSlot::ALL {
            items.push(ContextItem {
                label: self.tr_args(
                    "Dock {dock}",
                    &[("dock", self.tr(dock.label()))],
                ),
                shortcut: None,
                disabled: false,
                action: ContextAction::PanelDock(panel, dock),
                separator: false,
                checked: Some(dock == current),
                mark: Some(crate::state::ContextMark::Radio),
                children: Vec::new(),
                indent: 0,
            });
        }
        items.push(ContextItem {
            label: self.tr_args(
                "Hide {panel}",
                &[("panel", self.tr(panel.label()))],
            ),
            shortcut: None,
            disabled: false,
            action: ContextAction::PanelHide(panel),

            separator: false,
            checked: None,
            mark: None,
            children: Vec::new(),
            indent: 0,
        });
        self.context_menu = Some(ContextMenu { x, y, items });
        cx.notify();
    }

    pub fn toggle_sender_compact(&mut self, cx: &mut Context<Self>) {
        let bottom = self.dock_panels(DockSlot::Bottom);
        if bottom.len() != 1 || bottom[0] != PanelName::Sender {
            return;
        }
        self.settings.sender_collapsed = !self.settings.sender_collapsed;
        let _ = self.settings.save();
        self.refresh_terminal_sizes(cx);
        cx.notify();
    }

    pub fn sender_can_compact(&self) -> bool {
        let bottom = self.dock_panels(DockSlot::Bottom);
        bottom.len() == 1 && bottom[0] == PanelName::Sender
    }
}
