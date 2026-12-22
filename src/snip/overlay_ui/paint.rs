use super::{SnipOverlaySession, HANDLE_HIT_RADIUS};
use crate::capture::ScreenRect;
use crate::snip::annotate::paint_op;
use crate::snip::spotlight::{
    dim_color, paint_dimmed_surround, paint_selection_size_tag, paint_window_spotlight_frame,
    paint_window_spotlight_tag, SEL_ACCENT,
};
use crate::snip::state::{
    hit_test_handle, logical_to_phys, monitor_under_point, phys_rect_to_logical,
    window_under_point, CaptureShape, DragMode, OverlayStage, ResizeHandle, ScreenPt,
};
use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2};

impl SnipOverlaySession {
    pub(super) fn render_selection_stage(
        &mut self,
        ui: &egui::Ui,
        painter: &Painter,
        canvas: Rect,
        sel_phys: ScreenRect,
        hover_pos: Option<Pos2>,
    ) {
        let bounds = self.window.bounds;
        self.mode_bar.rect = None;
        let sel_logical = phys_rect_to_logical(sel_phys, canvas, bounds);

        let clip_painter = ui.painter_at(sel_logical);
        for op in &self.doc.ops {
            paint_op(&clip_painter, op, &self.capture, canvas, bounds);
        }
        if let Some(ref draft) = self.in_progress {
            paint_op(&clip_painter, &draft.op, &self.capture, canvas, bounds);
        }

        paint_dimmed_surround(painter, canvas, sel_logical);

        let touches_edge = sel_phys.x <= bounds.x
            || sel_phys.y <= bounds.y
            || sel_phys.right() >= bounds.right()
            || sel_phys.bottom() >= bounds.bottom();
        painter.rect_stroke(
            sel_logical,
            0.0,
            Stroke::new(if touches_edge { 2.0 } else { 1.5 }, SEL_ACCENT),
            if touches_edge {
                StrokeKind::Inside
            } else {
                StrokeKind::Middle
            },
        );

        if self.stage.is_adjusting() {
            let active_handle = match self.stage {
                OverlayStage::Adjusting {
                    drag: Some(DragMode::Resize { handle, .. }),
                    ..
                } => Some(handle),
                _ => hover_pos
                    .filter(|_| self.in_progress.is_none())
                    .and_then(|p| hit_test_handle(p, sel_logical, HANDLE_HIT_RADIUS)),
            };
            paint_resize_handles(painter, sel_logical, active_handle);
        }

        paint_selection_size_tag(
            painter,
            sel_logical,
            sel_phys,
            canvas,
            self.actions_bar.rect,
        );

        self.render_inline_text_editor(ui.ctx(), canvas, bounds);
    }

    pub(super) fn render_idle_preview(
        &self,
        painter: &Painter,
        canvas: Rect,
        hover_pos: Option<Pos2>,
        over_mode_bar: bool,
    ) {
        let bounds = self.window.bounds;
        let hover = hover_pos.filter(|_| !over_mode_bar);
        match self.capture_shape {
            CaptureShape::Area => paint_crosshair(painter, canvas, hover),
            CaptureShape::Window if over_mode_bar => {
                painter.rect_filled(canvas, 0.0, dim_color());
            }
            CaptureShape::Window => {
                let pt = hover
                    .map(|pos| logical_to_phys(pos, canvas, bounds))
                    .unwrap_or(self.last_cursor_phys);
                if let Some(window) = window_under_point(pt, &self.windows) {
                    self.paint_spotlight(painter, canvas, window.rect, &window.title);
                } else {
                    self.paint_monitor(painter, canvas, pt, "Desktop");
                }
            }
            CaptureShape::FullScreen => {
                let mon = self.active_idle_monitor;
                let pt = hover
                    .map(|pos| logical_to_phys(pos, canvas, bounds))
                    .unwrap_or_else(|| ScreenPt {
                        x: mon.x + mon.width / 2,
                        y: mon.y + mon.height / 2,
                    });
                self.paint_monitor(painter, canvas, pt, "Full Screen");
            }
            CaptureShape::AllDisplays => {
                if self.monitors.is_empty() {
                    paint_window_spotlight_frame(painter, canvas, canvas);
                } else {
                    for &mon in &self.monitors {
                        let mon_log = phys_rect_to_logical(mon, canvas, bounds);
                        paint_window_spotlight_frame(painter, mon_log, canvas);
                    }
                }
                let tag_mon_log = phys_rect_to_logical(self.active_idle_monitor, canvas, bounds);
                paint_window_spotlight_tag(painter, tag_mon_log, bounds, canvas, "All Displays");
            }
        }
    }

    fn paint_monitor(&self, painter: &Painter, canvas: Rect, pt: ScreenPt, single_label: &str) {
        let (idx, monitor) = monitor_under_point(pt, &self.monitors, self.window.bounds);
        let label = if self.monitors.len() > 1 {
            format!("Display {idx}")
        } else {
            single_label.to_owned()
        };
        self.paint_spotlight(painter, canvas, monitor, &label);
    }

    fn paint_spotlight(&self, painter: &Painter, canvas: Rect, target: ScreenRect, label: &str) {
        let logical = phys_rect_to_logical(target, canvas, self.window.bounds);
        paint_dimmed_surround(painter, canvas, logical);
        paint_window_spotlight_frame(painter, logical, canvas);
        paint_window_spotlight_tag(painter, logical, target, canvas, label);
    }
}

fn paint_crosshair(painter: &Painter, canvas: Rect, hover: Option<Pos2>) {
    painter.rect_filled(canvas, 0.0, dim_color());
    if let Some(pos) = hover {
        let guide = Stroke::new(1.0, Color32::from_rgba_unmultiplied(226, 232, 240, 110));
        painter.line_segment(
            [
                Pos2::new(canvas.left(), pos.y),
                Pos2::new(canvas.right(), pos.y),
            ],
            guide,
        );
        painter.line_segment(
            [
                Pos2::new(pos.x, canvas.top()),
                Pos2::new(pos.x, canvas.bottom()),
            ],
            guide,
        );
    }
}

fn paint_resize_handles(
    painter: &egui::Painter,
    sel_logical: Rect,
    active_handle: Option<ResizeHandle>,
) {
    let shadow_col = Color32::from_rgba_unmultiplied(0, 0, 0, 105);
    let glow_col = Color32::from_rgba_unmultiplied(255, 77, 46, 68);
    let show_h_edges = sel_logical.width() >= 48.0;
    let show_v_edges = sel_logical.height() >= 48.0;

    for handle in ResizeHandle::ALL {
        let is_active = active_handle == Some(handle);
        let center = handle.anchor_pos(sel_logical);

        match handle {
            ResizeHandle::Nw | ResizeHandle::Ne | ResizeHandle::Se | ResizeHandle::Sw => {
                let outer_r = if is_active { 5.4 } else { 4.4 };
                let inner_r = if is_active { 3.4 } else { 2.8 };
                if is_active {
                    painter.circle_filled(center, outer_r + 3.0, glow_col);
                } else {
                    painter.circle_filled(center + Vec2::new(0.0, 0.8), outer_r + 1.4, shadow_col);
                }
                painter.circle_filled(center, outer_r, SEL_ACCENT);
                painter.circle_filled(center, inner_r, Color32::WHITE);
            }
            ResizeHandle::N | ResizeHandle::S | ResizeHandle::E | ResizeHandle::W => {
                let horiz = matches!(handle, ResizeHandle::N | ResizeHandle::S);
                if (horiz && !show_h_edges) || (!horiz && !show_v_edges) {
                    continue;
                }
                let (long, short) = if is_active { (18.0, 5.6) } else { (14.0, 4.6) };
                let size = if horiz {
                    Vec2::new(long, short)
                } else {
                    Vec2::new(short, long)
                };
                let pill = Rect::from_center_size(center, size);
                if is_active {
                    painter.rect_filled(pill.expand(2.5), CornerRadius::same(5), glow_col);
                } else {
                    painter.rect_filled(
                        pill.translate(Vec2::new(0.0, 0.8)).expand(1.0),
                        CornerRadius::same(4),
                        shadow_col,
                    );
                }
                painter.rect_filled(pill, CornerRadius::same(3), SEL_ACCENT);
                painter.rect_filled(pill.shrink(1.25), CornerRadius::same(2), Color32::WHITE);
            }
        }
    }
}
