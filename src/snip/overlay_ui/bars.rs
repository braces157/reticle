use super::paint::paint_record_hint_pill;
use super::{KeyOutcome, SnipOverlaySession};
use crate::snip::state::{
    OverlayIntent, OverlayStage, SnipCommand, active_monitor_for, compute_actions_bar_below_pos,
    compute_draw_rail_pos, compute_mode_bar_pos_for_chrome, compute_overlay_chrome,
    phys_rect_to_logical,
};
use crate::snip::toolbar::{
    ActionsBarEvent, DrawBarEvent, DrawBarViewState, ModeBarEvent, RecordBarEvent,
    render_actions_bar, render_capture_mode_bar, render_color_size_popover, render_draw_tools_bar,
    render_record_confirm_bar, render_record_settings_popover,
};
use egui::{Area, Id, Order, Painter, Pos2, Rect, Vec2};

pub(super) struct FloatingBar {
    id: Id,
    pub(super) size: Vec2,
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
        painter: &Painter,
    ) -> Option<ModeBarEvent> {
        let bounds = self.window.bounds;
        let (monitor_phys, sel_logical) = match self.stage {
            OverlayStage::Adjusting { rect, .. } => (
                active_monitor_for(rect, &self.monitors, bounds),
                Some(phys_rect_to_logical(rect, canvas, bounds)),
            ),
            _ => (self.active_idle_monitor, None),
        };
        let monitor = phys_rect_to_logical(monitor_phys, canvas, bounds);
        let chrome = compute_overlay_chrome(sel_logical, monitor);
        let pos = compute_mode_bar_pos_for_chrome(monitor, self.mode_bar.size, chrome);
        let (bar_rect, (mode_ev, sliders_rect)) =
            self.mode_bar.show(ctx, Order::Foreground, pos, |ui| {
                render_capture_mode_bar(
                    ui,
                    self.intent,
                    self.capture_shape,
                    self.monitors.len().max(1),
                    &self.record_settings,
                    self.record_settings_open,
                )
            });

        if self.intent == OverlayIntent::Record && self.record_settings_open {
            let pop_w = self.record_settings_popover.size.x;
            let pop_h = self.record_settings_popover.size.y;
            let anchor_x = sliders_rect
                .map(|r| r.right())
                .unwrap_or(bar_rect.right() - 40.0);
            let pop_x = (anchor_x - pop_w + 49.0).clamp(
                monitor.left() + 8.0,
                (monitor.right() - pop_w - 8.0).max(monitor.left() + 8.0),
            );
            let pop_y = if chrome.low {
                (bar_rect.top() - 10.0 - pop_h).max(monitor.top() + 8.0)
            } else {
                (bar_rect.bottom() + 10.0)
                    .min((monitor.bottom() - pop_h - 8.0).max(monitor.top() + 8.0))
            };
            let (_, ev) = self.record_settings_popover.show(
                ctx,
                Order::Tooltip,
                Pos2::new(pop_x, pop_y),
                |ui| render_record_settings_popover(ui, &self.record_settings),
            );
            if let Some(ev) = ev {
                self.apply_record_settings_popover_event(ev);
            }
        } else {
            self.record_settings_popover.rect = None;
        }

        if self.stage == OverlayStage::Idle
            && let Some(ref hint) = self.record_hint
        {
            paint_record_hint_pill(
                painter,
                Pos2::new(bar_rect.center().x, bar_rect.bottom() + 14.0),
                hint,
            );
        }

        mode_ev
    }

    pub(super) fn render_adjusting_toolbars(
        &mut self,
        ctx: &egui::Context,
        canvas: Rect,
        painter: &Painter,
    ) -> Option<KeyOutcome> {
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
        let monitor_phys = active_monitor_for(rect, &self.monitors, bounds);
        let monitor = phys_rect_to_logical(monitor_phys, canvas, bounds);
        let chrome = compute_overlay_chrome(Some(selection), monitor);

        if self.intent == OverlayIntent::Record {
            self.actions_bar.rect = None;
            self.draw_bar.rect = None;
            self.color_popover.rect = None;

            let bar_pos = compute_actions_bar_below_pos(
                selection,
                self.record_confirm_bar.size,
                monitor,
                chrome,
                None,
            );
            let (confirm_rect, ev) =
                self.record_confirm_bar
                    .show(ctx, Order::Foreground, bar_pos, |ui| {
                        render_record_confirm_bar(ui, monitor)
                    });
            let mut outcome = None;
            if let Some(ev) = ev {
                match ev {
                    RecordBarEvent::StartRecord => {
                        outcome = self.build_record_request(bounds).map(KeyOutcome::Record);
                    }
                    RecordBarEvent::Cancel => {
                        outcome = Some(KeyOutcome::Command(SnipCommand::Cancel));
                    }
                }
            }
            if let Some(ref hint) = self.record_hint {
                paint_record_hint_pill(
                    painter,
                    Pos2::new(confirm_rect.center().x, confirm_rect.top() - 18.0),
                    hint,
                );
            }
            return outcome;
        }

        self.record_confirm_bar.rect = None;

        // Vertical rail on the left (falls back to flat horizontal bar when vertical space is tight).
        let vertical_est = Vec2::new(40.0, 334.0);
        let flat_est = Vec2::new(334.0, 40.0);
        let (draw_pos, flat) =
            compute_draw_rail_pos(selection, vertical_est, flat_est, monitor, chrome);
        let draw_state = DrawBarViewState {
            active_tool: self.active_tool,
            active_color: self.active_color,
            can_undo: self.doc.can_undo(),
            can_redo: self.doc.can_redo(),
            color_popover_open: self.color_popover_open,
        };
        let (draw_rect, (event, swatch)) =
            self.draw_bar.show(ctx, Order::Foreground, draw_pos, |ui| {
                render_draw_tools_bar(ui, &draw_state, flat)
            });
        if let Some(event) = event {
            self.apply_draw_bar_event(event);
        }

        let actions_min_x = if flat {
            None
        } else {
            Some(draw_rect.right() + 8.0)
        };
        let mut actions_pos = compute_actions_bar_below_pos(
            selection,
            self.actions_bar.size,
            monitor,
            chrome,
            actions_min_x,
        );
        // In compact mode both bars can dock inside a full-height selection.
        if flat
            && draw_rect
                .expand(4.)
                .intersects(Rect::from_min_size(actions_pos, self.actions_bar.size))
        {
            actions_pos.y = (draw_rect.top() - 8. - self.actions_bar.size.y).max(chrome.min);
        }
        let (_, actions_ev) =
            self.actions_bar
                .show(ctx, Order::Foreground, actions_pos, render_actions_bar);
        let command = actions_ev.map(|ActionsBarEvent::Command(cmd)| KeyOutcome::Command(cmd));

        if self.color_popover_open {
            self.render_color_popover(ctx, draw_rect, swatch.unwrap_or(draw_rect), monitor, flat);
        } else {
            self.color_popover.rect = None;
        }
        command
    }

    pub(super) fn hide_adjusting_toolbars(&mut self) {
        self.actions_bar.rect = None;
        self.draw_bar.rect = None;
        self.color_popover.rect = None;
        self.record_confirm_bar.rect = None;
    }

    fn render_color_popover(
        &mut self,
        ctx: &egui::Context,
        draw_rect: Rect,
        swatch_rect: Rect,
        monitor: Rect,
        flat: bool,
    ) {
        let pop_w = self.color_popover.size.x;
        let pop_h = self.color_popover.size.y;
        let (pop_x, pop_y) = if flat {
            let x = (swatch_rect.center().x - pop_w * 0.5).clamp(
                monitor.left() + 8.0,
                (monitor.right() - pop_w - 8.0).max(monitor.left() + 8.0),
            );
            let y = if draw_rect.top() - 10.0 - pop_h >= monitor.top() + 8.0 {
                draw_rect.top() - 10.0 - pop_h
            } else {
                (draw_rect.bottom() + 10.0)
                    .min((monitor.bottom() - pop_h - 8.0).max(monitor.top() + 8.0))
            };
            (x, y)
        } else {
            let x = if draw_rect.right() + 12.0 + pop_w <= monitor.right() - 8.0 {
                draw_rect.right() + 12.0
            } else {
                (draw_rect.left() - 12.0 - pop_w).max(monitor.left() + 8.0)
            };
            let y = (swatch_rect.top() - 4.0).clamp(
                monitor.top() + 8.0,
                (monitor.bottom() - pop_h - 8.0).max(monitor.top() + 8.0),
            );
            (x, y)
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
