//! Docked panel areas, their splitters and the panel drag preview overlay.

use gpui::prelude::*;
use gpui::{AnyElement, Context, MouseButton, MouseDownEvent, canvas, div, px, rgb};

use crate::panel_dock::{DockSlot, PanelName};
use crate::settings::{BOTTOM_MAX, SIDEBAR_MAX, SIDEBAR_MIN};
use crate::state::{DockDrag, EdgeTermApp, MENU_H};
use crate::theme::Theme;

const SPLITTER_PX: f32 = 5.0;

impl EdgeTermApp {
    pub fn render_panel(
        &self,
        panel: PanelName,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match panel {
            PanelName::Sessions => self.render_session_panel(theme, cx).into_any_element(),
            PanelName::Filer => self.render_filer_panel(theme, cx),
            PanelName::Sender => self.render_sender_panel(theme, cx),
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
        let bottom_h = if !self.dock_panels(DockSlot::Bottom).is_empty() {
            self.bottom_dock_height() + SPLITTER_PX
        } else {
            0.0
        };
        let side_extent = (body_h - bottom_h).max(1.0);
        let bottom_extent = self.window_size.0.max(1.0);
        let mut container = div()
            .flex()
            .flex_grow(1.0)
            .min_w(px(0.0))
            .min_h(px(0.0))
            .when(side, |d| d.flex_col())
            .when(!side, |d| d.flex_row());
        for (index, panel) in panels.iter().copied().enumerate() {
            if index > 0 {
                let previous = panels[index - 1];
                let extent = if side { side_extent } else { bottom_extent };
                let start_x = self.window_size.0;
                let _ = start_x;
                container = container.child(self.render_dock_inner_splitter(
                    dock, previous, panel, extent, total, side, theme, cx,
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
                .child(self.render_panel(panel, theme, cx));
            container = container.child(wrapper);
        }
        container.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_dock_inner_splitter(
        &self,
        dock: DockSlot,
        a: PanelName,
        b: PanelName,
        extent: f32,
        total_weight: f32,
        side: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut bar = div()
            .flex_shrink_0()
            .bg(rgb(theme.border))
            .hover(move |style| style.bg(rgb(theme.accent)))
            .when(side, |d| d.h(px(SPLITTER_PX)).w_full().cursor_row_resize())
            .when(!side, |d| d.w(px(SPLITTER_PX)).h_full().cursor_col_resize());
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

    /// The splitter beside the left/right/bottom dock.
    pub fn render_dock_splitter(
        &self,
        dock: DockSlot,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side = dock.is_side();
        let mut bar = div()
            .flex_shrink_0()
            .bg(rgb(theme.border))
            .hover(move |style| style.bg(rgb(theme.accent)))
            .when(side, |d| d.w(px(SPLITTER_PX)).h_full().cursor_col_resize())
            .when(!side, |d| d.h(px(SPLITTER_PX)).w_full().cursor_row_resize());
        bar = bar.on_mouse_down(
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

    pub fn dock_side_width(&self) -> f32 {
        self.settings.sidebar_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX)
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

    /// True while a panel is being dragged (used to dim the body).
    pub fn dragging_panel(&self) -> bool {
        matches!(&self.drag, Some(DockDrag::PanelMove { active: true, .. }))
    }

    /// Whether a splitter drag is active on the workspace.
    pub fn dragging_pane_split(&self) -> bool {
        matches!(&self.drag, Some(DockDrag::PaneSplit { .. }))
    }

    pub fn app_body_height(&self) -> f32 {
        (self.window_size.1 - MENU_H).max(1.0)
    }

    pub fn clamped_sidebar(&self) -> f32 {
        self.settings.sidebar_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX)
    }

    pub fn clamped_bottom(&self) -> f32 {
        self.settings.bottom_height.clamp(80.0, BOTTOM_MAX)
    }
}
