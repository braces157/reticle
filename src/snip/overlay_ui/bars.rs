use super::SnipOverlaySession;
use crate::snip::state::{
    OverlayStage, SnipCommand, active_monitor_for, compute_actions_bar_pos, compute_draw_bar_pos,
    compute_mode_bar_pos, phys_rect_to_logical,
};
use crate::snip::toolbar::{
    DrawBarEvent, DrawBarViewState, ModeBarEvent, render_actions_bar, render_capture_mode_bar,
    render_color_size_popover, render_draw_tools_bar,
};
use egui::{Area, Id, Order, Pos2, Rect, Vec2};

pub(super) struct FloatingBar {
    id: Id,
    size: Vec2,
    pub(super) rect: Option<Rect>,
}

impl FloatingBar {
    pub(super) fn new(name: &'static str, width: f32, height: f32) -> Self {
        Self {
            id: Id::unique(name),
            size: Vec2::new(width, height),
            rect: None,
        }
    }

    fn show<R>(
        &mut self,
        ctx: &egui::Context,
        order: Order,
        pos: Pos2,
        content: impl FnOnce(&mut egui::Ui) -> R,
    ) -> (Rect, R) {
        let response = Area::new(self.id)
            .order(order)
            .fixed_pos(pos)
            .show(ctx, content);
        let rect = response.response.rect;
        self.rect = Some(rect);
        if (rect.size() - self.size).length_sq() > 1.0 {
            self.size = rect.size();
            ctx.request_repaint();
        }
        (rect, response.inner)
    }
}

impl SnipOverlaySession {
    pub(super) fn render_mode_bar(
        &mut self,
        ctx: &egui::Context,
        canvas: Rect,
    ) -> Option<ModeBarEvent> {
        let monitor = phys_rect_to_logical(self.active_idle_monitor, canvas, self.window.bounds);
        let pos = compute_mode_bar_pos(monitor, self.mode_bar.size);
        self.mode_bar
            .show(ctx, Order::Foreground, pos, |ui| {
                render_capture_mode_bar(ui, self.capture_shape, self.monitors.len().max(1))
            })
            .1
    }

    pub(super) fn render_adjusting_toolbars(
        &mut self,
        ctx: &egui::Context,
        canvas: Rect,
    ) -> Option<SnipCommand> {
        let OverlayStage::Adjusting { rect, drag: None } = self.stage else {
            self.hide_adjusting_toolbars();
            return None;
        };
        if self.in_progress.is_some() {
            self.hide_adjusting_toolbars();
            return None;
        }

        let bounds = self.window.bounds;
        let selection = phys_rect_to_logical(rect, canvas, bounds);
        let monitor = active_monitor_for(rect, &self.monitors, bounds);
        let monitor = phys_rect_to_logical(monitor, canvas, bounds);
        let pos = compute_actions_bar_pos(selection, self.actions_bar.size, monitor);
        let (actions, command) =
            self.actions_bar
                .show(ctx, Order::Foreground, pos, render_actions_bar);
        let draw_pos = compute_draw_bar_pos(
            selection,
            self.draw_bar.size,
            monitor,
            actions.top() >= selection.bottom(),
        );
        let draw_state = DrawBarViewState {
            active_tool: self.active_tool,
            active_color: self.active_color,
            can_undo: self.doc.can_undo(),
            can_redo: self.doc.can_redo(),
            color_popover_open: self.color_popover_open,
        };
        let (draw, (event, swatch)) = self.draw_bar.show(ctx, Order::Foreground, draw_pos, |ui| {
            render_draw_tools_bar(ui, &draw_state)
        });
        if let Some(event) = event {
            self.apply_draw_bar_event(event);
        }
        if self.color_popover_open {
            self.render_color_popover(ctx, draw, swatch.unwrap_or(draw).center().x, monitor);
        } else {
            self.color_popover.rect = None;
        }
        command
    }

    pub(super) fn hide_adjusting_toolbars(&mut self) {
        self.actions_bar.rect = None;
        self.draw_bar.rect = None;
        self.color_popover.rect = None;
    }

    fn render_color_popover(
        &mut self,
        ctx: &egui::Context,
        draw_rect: Rect,
        anchor_x: f32,
        monitor: Rect,
    ) {
        let pop_w = self.color_popover.size.x;
        let pop_h = self.color_popover.size.y;
        let pop_x = (anchor_x - pop_w * 0.5).clamp(
            monitor.left() + 8.0,
            (monitor.right() - pop_w - 8.0).max(monitor.left() + 8.0),
        );
        let pop_y = if draw_rect.bottom() + 8.0 + pop_h <= monitor.bottom() - 8.0 {
            draw_rect.bottom() + 8.0
        } else {
            (draw_rect.top() - 8.0 - pop_h).max(monitor.top() + 8.0)
        };

        let (_, event) =
            self.color_popover
                .show(ctx, Order::Tooltip, Pos2::new(pop_x, pop_y), |ui| {
                    render_color_size_popover(ui, self.active_color, self.stroke_size)
                });
        if let Some(event) = event {
            self.apply_draw_bar_event(event);
        }
    }

    fn apply_draw_bar_event(&mut self, event: DrawBarEvent) {
        match event {
            DrawBarEvent::ToggleTool(tool) => {
                self.commit_pending_text();
                self.color_popover_open = false;
                self.toggle_tool(tool);
            }
            DrawBarEvent::ToggleColorPopover => {
                self.color_popover_open = !self.color_popover_open;
            }
            DrawBarEvent::SelectColor(col) => {
                self.active_color = col;
                self.color_popover_open = false;
            }
            DrawBarEvent::SelectSize(size) => {
                self.stroke_size = size;
            }
            DrawBarEvent::Undo => {
                self.commit_pending_text();
                if self.doc.undo() {
                    self.doc_revision = self.doc_revision.wrapping_add(1);
                }
            }
            DrawBarEvent::Redo => {
                if self.doc.redo() {
                    self.doc_revision = self.doc_revision.wrapping_add(1);
                }
            }
        }
    }
}
