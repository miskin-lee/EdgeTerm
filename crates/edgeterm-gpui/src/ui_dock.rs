//! Docked panel areas, their splitters and the panel drag preview overlay.

use gpui::prelude::*;
use gpui::{AnyElement, Context, MouseButton, MouseDownEvent, canvas, div, px, rgb};

use crate::layout::SPLITTER_PX;
use crate::panel_dock::{DockSlot, PanelName};
use crate::state::{DockDrag, EdgeTermApp};
use crate::theme::Theme;

impl EdgeTermApp {
    pub fn render_panel(
        &self,
        panel: PanelName,
        side: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match panel {
            PanelName::Sessions => self.render_session_panel(theme, cx).into_any_element(),
            PanelName::Filer => self.render_filer_panel(theme, cx),
            PanelName::Sender => self.render_sender_panel(side, theme, cx),
            PanelName::Monitor => self.render_monitor_panel(theme, cx),
        }
    }

    /// Panels in a dock separated by draggable splitters. Panels share the
    /// dock by weight; each keeps at least 72px while a splitter moves.
    pub fn render_dock_area(
        &self,
        dock: DockSlot,
        panels: &[PanelName],
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side = dock.is_side();
        let total: f32 = panels.iter().map(|p| self.panel_weight(*p)).sum();
        let total = if total > 0.0 { total } else { 1.0 };
        let (_, body_h) = self.app_body_pixels();
        let bottom_h = if self.dock_has_panels(DockSlot::Bottom) {
            self.bottom_dock_height()
        } else {
            0.0
        };
        let side_extent = (body_h - bottom_h).max(1.0);
        let bottom_extent = self.window_size.0.max(1.0);
        let extent = if side { side_extent } else { bottom_extent };
        let mut container = div()
            .relative()
            .flex()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0))
            .when(side, |d| d.flex_col())
            .when(!side, |d| d.flex_row());
        let mut splitters = Vec::new();
        let mut offset = 0.0;
        for (index, panel) in panels.iter().copied().enumerate() {
            if index > 0 {
                let previous = panels[index - 1];
                splitters.push(self.render_dock_inner_splitter(
                    dock, previous, panel, offset, extent, total, side, theme, cx,
                ));
            }
            let weight = self.panel_weight(panel) / total;
            let dragging = matches!(
                &self.drag,
                Some(DockDrag::PanelMove { panel: p, active: true, .. }) if *p == panel
            );
            let bounds_map = self.dock_slot_bounds.clone();
            let bounds_key = (dock, panel);
            let wrapper = div()
                .relative()
                .flex()
                .flex_grow(weight)
                .flex_basis(px(0.0))
                .min_w(px(0.0))
                .min_h(px(0.0))
                .overflow_hidden()
                .when(dragging, |d| d.opacity(0.55))
                .child(
                    canvas(
                        move |bounds, _, _| {
                            bounds_map.lock().insert(bounds_key, bounds);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
                .child(self.render_panel(panel, side, theme, cx));
            container = container.child(wrapper);
            offset += weight * extent;
        }
        for splitter in splitters {
            container = container.child(splitter);
        }
        container.into_any_element()
    }

    fn render_dock_inner_splitter(
        &self,
        dock: DockSlot,
        a: PanelName,
        b: PanelName,
        offset: f32,
        extent: f32,
        total_weight: f32,
        side: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hit = SPLITTER_PX;
        let mut bar = div()
            .absolute()
            .hover(move |style| style.bg(gpui::rgba((theme.accent << 8) | 0x55)))
            .when(side, |d| {
                d.left(px(0.0))
                    .top(px(offset - hit / 2.0))
                    .w_full()
                    .h(px(hit))
                    .cursor_row_resize()
            })
            .when(!side, |d| {
                d.top(px(0.0))
                    .left(px(offset - hit / 2.0))
                    .h_full()
                    .w(px(hit))
                    .cursor_col_resize()
            });
        bar = bar.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.begin_panel_slot_drag(
                    dock,
                    a,
                    b,
                    f32::from(event.position.x),
                    f32::from(event.position.y),
                    extent,
                    total_weight,
                    cx,
                );
            }),
        );
        bar.into_any_element()
    }

    /// The invisible splitter hit area straddling the seam beside a dock.
    /// `offset` is the dock width for side docks or its height for the bottom
    /// dock, measured from the corresponding window edge.
    pub fn render_dock_splitter(
        &self,
        dock: DockSlot,
        offset: f32,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hit = SPLITTER_PX;
        let mut bar = match dock {
            DockSlot::Left => div()
                .absolute()
                .top_0()
                .h_full()
                .left(px(offset - hit / 2.0))
                .w(px(hit))
                .cursor_col_resize(),
            DockSlot::Right => div()
                .absolute()
                .top_0()
                .h_full()
                .right(px(offset - hit / 2.0))
                .w(px(hit))
                .cursor_col_resize(),
            DockSlot::Bottom => div()
                .absolute()
                .bottom(px(offset - hit / 2.0))
                .w_full()
                .h(px(hit))
                .cursor_row_resize(),
        };
        bar = bar
            .hover(move |style| style.bg(gpui::rgba((theme.accent << 8) | 0x55)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.begin_panel_size_drag(
                        dock,
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                }),
            );
        bar.into_any_element()
    }

    pub fn dock_side_width(&self, dock: DockSlot) -> f32 {
        self.sidebar_width_px(dock)
    }

    pub fn render_panel_drop_overlay(&self, lang: &str, theme: Theme) -> Option<gpui::Div> {
        let Some(DockDrag::PanelMove {
            active: true,
            target: Some(target),
            ..
        }) = &self.drag
        else {
            return None;
        };
        let (x, y, w, h) = target.area;
        let dock_label = match target.dock {
            DockSlot::Left => "Left",
            DockSlot::Right => "Right",
            DockSlot::Bottom => "Bottom",
        };
        let label = crate::i18n::translate(
            lang,
            "Dock {dock}",
            &[("dock", crate::i18n::t(lang, dock_label))],
        );
        let mut overlay = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .border_1()
            .border_color(rgb(theme.accent))
            .bg(gpui::rgba((theme.accent << 8) | 0x22))
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(theme.fg))
            .text_size(px(11.0))
            .child(label);
        if let Some((lx, ly, lw, lh)) = target.line {
            overlay = overlay.child(
                div()
                    .absolute()
                    .left(px(lx - x))
                    .top(px(ly - y))
                    .w(px(lw))
                    .h(px(lh))
                    .bg(rgb(theme.accent)),
            );
        }
        Some(overlay)
    }
}
