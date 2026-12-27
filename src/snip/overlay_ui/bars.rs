use super::paint::paint_record_hint_pill;
use super::{KeyOutcome, MonitorSpace, SnipOverlaySession};
use crate::snip::state::{
    OverlayIntent, OverlayStage, SnipCommand, active_monitor_for, avoid_draw_rail,
    compute_actions_bar_below_pos, compute_draw_rail_pos, compute_mode_bar_pos_for_chrome,
    compute_overlay_chrome, phys_rect_to_logical,
};
use crate::snip::toolbar::{
    ActionsBarEvent, DrawBarEvent, DrawBarViewState, ModeBarEvent, RecordBarEvent,
    render_actions_bar, render_capture_mode_bar, render_color_size_popover, render_draw_tools_bar,
    render_record_confirm_bar, render_record_settings_popover,
};
use egui::{Area, Id, LayerId, Order, Painter, Pos2, Rect, Vec2, emath::TSTransform};

pub(super) struct FloatingBar {
    id: Id,
    pub(super) size: Vec2,
    pub(super) rect: Option<Rect>,
    last_scale: f32,
}

impl FloatingBar {
    pub(super) fn new(name: &'static str, width: f32, height: f32) -> Self {
        Self {
            id: Id::unique(name),
            size: Vec2::new(width, height),
            rect: None,
            last_scale: 1.0,
        }
    }

    /// Shows the bar at `pos_dp` (in the active monitor's native DIP space), applying a layer
    /// transform when the monitor's DPI differs from the spanning overlay HWND's DPI.
    /// Returns `(rect_in_dp, local_origin, inner)`.
    fn show<R>(
        &mut self,
        ctx: &egui::Context,
        order: Order,
        space: MonitorSpace,
        pos_dp: Pos2,
        content: impl FnOnce(&mut egui::Ui) -> R,
    ) -> (Rect, Pos2, R) {
        let canvas_pos = space.pos_to_canvas(pos_dp);
        let scaled = (space.ui_scale - 1.0).abs() > 1e-4;
        let layer_id = LayerId::new(order, self.id);
        let transform = if scaled {
            TSTransform::new(canvas_pos.to_vec2(), space.ui_scale)
        } else {
            TSTransform::IDENTITY
        };
        ctx.set_transform_layer(layer_id, transform);
        let response = Area::new(self.id)
            .order(order)
            .constrain(false)
            .fixed_pos(if scaled { Pos2::ZERO } else { canvas_pos })
            .show(ctx, content);
        let local_rect = response.response.rect;
        let global_rect = if scaled {
            transform * local_rect
        } else {
            local_rect
        };
        self.rect = Some(global_rect);
        if (local_rect.size() - self.size).length_sq() > 1.0
            || (space.ui_scale - self.last_scale).abs() > 1e-4
        {
            self.size = local_rect.size();
            self.last_scale = space.ui_scale;
            ctx.request_repaint();
        }
        let dp_rect = Rect::from_min_size(pos_dp, local_rect.size());
        (dp_rect, local_rect.min, response.inner)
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
        let space = self.monitor_space_for(ctx, canvas, monitor_phys);
        let monitor = space.dp_rect;
        let sel_dp = sel_logical.map(|r| space.rect_to_dp(r));
        let chrome = compute_overlay_chrome(sel_dp, monitor);
        let pos_dp = compute_mode_bar_pos_for_chrome(monitor, self.mode_bar.size, chrome);
        let (bar_dp, bar_local_min, (mode_ev, sliders_rect)) =
            self.mode_bar
                .show(ctx, Order::Foreground, space, pos_dp, |ui| {
                    render_capture_mode_bar(
                        ui,
                        self.intent,
                        self.capture_shape,
                        self.monitors.len().max(1),
                        &self.record_settings,
                        self.record_settings_open,
                        Some(space.canvas_rect),
                    )
                });

        if self.intent == OverlayIntent::Record && self.record_settings_open {
            let pop_w = self.record_settings_popover.size.x;
            let pop_h = self.record_settings_popover.size.y;
            let sliders_dp = sliders_rect.map(|r| r.translate(bar_dp.min - bar_local_min));
            let anchor_x = sliders_dp
                .map(|r| r.right())
                .unwrap_or(bar_dp.right() - 40.0);
            let pop_x = (anchor_x - pop_w + 49.0).clamp(
                monitor.left() + 8.0,
                (monitor.right() - pop_w - 8.0).max(monitor.left() + 8.0),
            );
            let pop_y = if chrome.low {
                (bar_dp.top() - 10.0 - pop_h).max(monitor.top() + 8.0)
            } else {
                (bar_dp.bottom() + 10.0)
                    .min((monitor.bottom() - pop_h - 8.0).max(monitor.top() + 8.0))
            };
            let (_, _, ev) = self.record_settings_popover.show(
                ctx,
                Order::Tooltip,
                space,
                Pos2::new(pop_x, pop_y),
                |ui| {
                    render_record_settings_popover(
                        ui,
                        &self.record_settings,
                        Some(space.canvas_rect),
                    )
                },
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
                space.pos_to_canvas(Pos2::new(bar_dp.center().x, bar_dp.bottom() + 14.0)),
                hint,
                space.ui_scale,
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
        let selection_canvas = phys_rect_to_logical(rect, canvas, bounds);
        let monitor_phys = active_monitor_for(rect, &self.monitors, bounds);
        let space = self.monitor_space_for(ctx, canvas, monitor_phys);
        let monitor = space.dp_rect;
        let selection = space.rect_to_dp(selection_canvas);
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
            let (confirm_dp, _, ev) =
                self.record_confirm_bar
                    .show(ctx, Order::Foreground, space, bar_pos, |ui| {
                        render_record_confirm_bar(ui, space.canvas_rect)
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
                    space.pos_to_canvas(Pos2::new(confirm_dp.center().x, confirm_dp.top() - 18.0)),
                    hint,
                    space.ui_scale,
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
        let (draw_dp, draw_local_min, (event, swatch)) =
            self.draw_bar
                .show(ctx, Order::Foreground, space, draw_pos, |ui| {
                    render_draw_tools_bar(ui, &draw_state, flat, Some(space.canvas_rect))
                });
        if let Some(event) = event {
            self.apply_draw_bar_event(event);
        }

        let actions_min_x = if flat {
            None
        } else {
            Some(draw_dp.right() + 8.0)
        };
        let actions_pos = compute_actions_bar_below_pos(
            selection,
            self.actions_bar.size,
            monitor,
            chrome,
            actions_min_x,
        );
        let actions_pos =
            avoid_draw_rail(actions_pos, self.actions_bar.size, draw_dp, monitor, chrome);
        let blocker = self.scroll_blocker();
        let (_, _, actions_ev) =
            self.actions_bar
                .show(ctx, Order::Foreground, space, actions_pos, |ui| {
                    render_actions_bar(ui, blocker, Some(space.canvas_rect))
                });
        let command = actions_ev.map(|ActionsBarEvent::Command(cmd)| KeyOutcome::Command(cmd));

        if self.color_popover_open {
            let swatch_dp = swatch
                .map(|r| r.translate(draw_dp.min - draw_local_min))
                .unwrap_or(draw_dp);
            self.render_color_popover(ctx, space, draw_dp, swatch_dp, flat);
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
        space: MonitorSpace,
        draw_rect: Rect,
        swatch_rect: Rect,
        flat: bool,
    ) {
        let monitor = space.dp_rect;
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

        let (_, _, event) =
            self.color_popover
                .show(ctx, Order::Tooltip, space, Pos2::new(pop_x, pop_y), |ui| {
                    render_color_size_popover(
                        ui,
                        self.active_color,
                        self.stroke_size,
                        Some(space.canvas_rect),
                    )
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
