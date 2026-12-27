use super::{HANDLE_HIT_RADIUS, SnipOverlaySession};
use crate::capture::ScreenRect;
use crate::snip::annotate::paint_op;
use crate::snip::spotlight::{
    SEL_ACCENT, dim_color, paint_dimmed_surround, paint_selection_size_tag,
    paint_window_spotlight_frame, paint_window_spotlight_tag,
};
use crate::snip::state::{
    CaptureShape, DragMode, OverlayIntent, OverlayStage, ResizeHandle, ScreenPt,
    active_monitor_for, compute_overlay_chrome, hit_test_handle, logical_to_phys,
    monitor_under_point, phys_rect_to_logical, window_under_point,
};
use egui::{Color32, CornerRadius, FontId, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2};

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
        let sel_logical = phys_rect_to_logical(sel_phys, canvas, bounds);

        if self.intent == OverlayIntent::Still {
            let clip_painter = ui.painter_at(sel_logical);
            for op in &self.doc.ops {
                paint_op(&clip_painter, op, &self.capture, canvas, bounds);
            }
            if let Some(ref draft) = self.in_progress {
                paint_op(&clip_painter, &draft.op, &self.capture, canvas, bounds);
            }
        }

        paint_dimmed_surround(painter, canvas, sel_logical);

        let active_mon = active_monitor_for(sel_phys, &self.monitors, bounds);
        let space = self.monitor_space_for(ui.ctx(), canvas, active_mon);
        let mon_logical = space.canvas_rect;
        let ui_scale = space.ui_scale;
        let fits_single_mon = sel_phys.x >= active_mon.x
            && sel_phys.y >= active_mon.y
            && sel_phys.right() <= active_mon.right()
            && sel_phys.bottom() <= active_mon.bottom();
        let border_clip = if fits_single_mon { mon_logical } else { canvas };

        // Crisp 1px vermilion outline inside the selection bounds (matches preview).
        painter.with_clip_rect(border_clip).rect_stroke(
            sel_logical,
            0.0,
            Stroke::new((1.0 * ui_scale).max(0.75), SEL_ACCENT),
            StrokeKind::Inside,
        );

        if self.stage.is_adjusting() {
            let hit_radius = HANDLE_HIT_RADIUS * ui_scale;
            let active_handle = match self.stage {
                OverlayStage::Adjusting {
                    drag: Some(DragMode::Resize { handle, .. }),
                    ..
                } => Some(handle),
                _ => hover_pos
                    .filter(|_| self.in_progress.is_none())
                    .and_then(|p| hit_test_handle(p, sel_logical, hit_radius)),
            };
            paint_resize_handles(painter, sel_logical, border_clip, active_handle, ui_scale);
        }

        let resizing = matches!(
            self.stage,
            OverlayStage::Selecting { .. } | OverlayStage::Adjusting { drag: Some(_), .. }
        );
        let sel_dp = space.rect_to_dp(sel_logical);
        let chrome = compute_overlay_chrome(Some(sel_dp), space.dp_rect);
        paint_selection_size_tag(
            painter,
            sel_dp,
            sel_phys,
            space.dp_rect,
            space.canvas_rect.min,
            ui_scale,
            chrome,
            resizing,
        );

        if self.intent == OverlayIntent::Still {
            self.render_inline_text_editor(ui.ctx(), canvas, bounds);
        } else {
            self.text_box_rect = None;
        }
    }

    pub(super) fn render_idle_preview(
        &mut self,
        ctx: &egui::Context,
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
                if let Some(window) = window_under_point(pt, &self.windows).cloned() {
                    self.record_hint = None;
                    self.paint_spotlight(ctx, painter, canvas, window.rect, &window.title, false);
                } else if self.intent == OverlayIntent::Record {
                    painter.rect_filled(canvas, 0.0, dim_color());
                } else {
                    self.paint_monitor(ctx, painter, canvas, pt, "Desktop", false);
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
                self.paint_monitor(ctx, painter, canvas, pt, "Full Screen", true);
            }
            CaptureShape::AllDisplays => {
                if self.monitors.is_empty() {
                    paint_window_spotlight_frame(painter, canvas, canvas, 1.0);
                } else {
                    for &mon in &self.monitors {
                        let mon_space = self.monitor_space_for(ctx, canvas, mon);
                        paint_window_spotlight_frame(
                            painter,
                            mon_space.canvas_rect,
                            canvas,
                            mon_space.ui_scale,
                        );
                    }
                }
                let tag_space = self.monitor_space_for(ctx, canvas, self.active_idle_monitor);
                paint_window_spotlight_tag(
                    painter,
                    tag_space.canvas_rect,
                    bounds,
                    tag_space.canvas_rect,
                    "All Displays",
                    tag_space.ui_scale,
                );
            }
        }
    }

    fn paint_monitor(
        &self,
        ctx: &egui::Context,
        painter: &Painter,
        canvas: Rect,
        pt: ScreenPt,
        single_label: &str,
        clip_frame_to_target: bool,
    ) {
        let (idx, monitor) = monitor_under_point(pt, &self.monitors, self.window.bounds);
        let label = if self.monitors.len() > 1 {
            format!("Display {idx}")
        } else {
            single_label.to_owned()
        };
        self.paint_spotlight(ctx, painter, canvas, monitor, &label, clip_frame_to_target);
    }

    fn paint_spotlight(
        &self,
        ctx: &egui::Context,
        painter: &Painter,
        canvas: Rect,
        target: ScreenRect,
        label: &str,
        clip_frame_to_target: bool,
    ) {
        let bounds = self.window.bounds;
        let logical = phys_rect_to_logical(target, canvas, bounds);
        let target_mon = active_monitor_for(target, &self.monitors, bounds);
        let space = self.monitor_space_for(ctx, canvas, target_mon);
        paint_dimmed_surround(painter, canvas, logical);
        if clip_frame_to_target {
            paint_window_spotlight_frame(
                &painter.with_clip_rect(logical),
                logical,
                logical,
                space.ui_scale,
            );
        } else {
            paint_window_spotlight_frame(painter, logical, canvas, space.ui_scale);
        }
        paint_window_spotlight_tag(
            painter,
            logical,
            target,
            space.canvas_rect,
            label,
            space.ui_scale,
        );
    }
}

pub(super) fn paint_record_hint_pill(
    painter: &Painter,
    center_pos: Pos2,
    text: &str,
    ui_scale: f32,
) {
    let galley = painter.layout_no_wrap(
        text.to_string(),
        FontId::proportional(11.5 * ui_scale),
        crate::ui::theme::TEXT_SECONDARY,
    );
    let pad = Vec2::new(10.0, 5.0) * ui_scale;
    let pill = Rect::from_center_size(center_pos, galley.size() + pad * 2.0);
    let radius = CornerRadius::same(
        (crate::ui::theme::RADIUS_MD as f32 * ui_scale)
            .round()
            .max(1.0) as u8,
    );
    painter.rect_filled(pill, radius, crate::ui::theme::BG_OVERLAY_BAR);
    painter.rect_stroke(
        pill,
        radius,
        Stroke::new((1.0 * ui_scale).max(0.75), crate::ui::theme::BORDER_SUBTLE),
        StrokeKind::Inside,
    );
    painter.galley(pill.min + pad, galley, crate::ui::theme::TEXT_SECONDARY);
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

/// Clamps a resize handle's painted center strictly inside `clip_bounds` with margin so
/// full-monitor or seam-touching selections never bleed handles onto an adjacent monitor.
pub(super) fn clamped_handle_center(
    handle: ResizeHandle,
    sel_logical: Rect,
    clip_bounds: Rect,
    half_w: f32,
    half_h: f32,
) -> Pos2 {
    let raw = handle.anchor_pos(sel_logical);
    let min_x = (clip_bounds.left() + half_w).min(clip_bounds.center().x);
    let max_x = (clip_bounds.right() - half_w).max(clip_bounds.center().x);
    let min_y = (clip_bounds.top() + half_h).min(clip_bounds.center().y);
    let max_y = (clip_bounds.bottom() - half_h).max(clip_bounds.center().y);
    Pos2::new(raw.x.clamp(min_x, max_x), raw.y.clamp(min_y, max_y))
}

fn paint_resize_handles(
    painter: &egui::Painter,
    sel_logical: Rect,
    clip_bounds: Rect,
    active_handle: Option<ResizeHandle>,
    ui_scale: f32,
) {
    let clipped = painter.with_clip_rect(clip_bounds);
    let shadow_col = Color32::from_rgba_unmultiplied(0, 0, 0, 140);
    let edge_threshold = 76.0 * ui_scale;
    let show_h_edges = sel_logical.width() >= edge_threshold;
    let show_v_edges = sel_logical.height() >= edge_threshold;
    let corner_r = CornerRadius::same((2.0 * ui_scale).round().max(1.0) as u8);
    let shadow_expand = 0.8 * ui_scale;

    for handle in ResizeHandle::ALL {
        let is_active = active_handle == Some(handle);
        match handle {
            ResizeHandle::Nw | ResizeHandle::Ne | ResizeHandle::Se | ResizeHandle::Sw => {
                let arm = (if is_active { 17.0 } else { 13.0 }) * ui_scale;
                let thick = (3.0 * ui_scale).max(1.5);
                let inset = 2.0 * ui_scale;
                let center = clamped_handle_center(handle, sel_logical, clip_bounds, inset, inset);
                let (dx, dy) = match handle {
                    ResizeHandle::Nw => (1.0, 1.0),
                    ResizeHandle::Ne => (-1.0, 1.0),
                    ResizeHandle::Se => (-1.0, -1.0),
                    ResizeHandle::Sw => (1.0, -1.0),
                    _ => unreachable!(),
                };
                let (h_min_x, h_max_x) = if dx > 0.0 {
                    (center.x - inset, center.x - inset + arm)
                } else {
                    (center.x + inset - arm, center.x + inset)
                };
                let (h_min_y, h_max_y) = if dy > 0.0 {
                    (center.y - inset, center.y - inset + thick)
                } else {
                    (center.y + inset - thick, center.y + inset)
                };
                let (v_min_x, v_max_x) = if dx > 0.0 {
                    (center.x - inset, center.x - inset + thick)
                } else {
                    (center.x + inset - thick, center.x + inset)
                };
                let (v_min_y, v_max_y) = if dy > 0.0 {
                    (center.y - inset, center.y - inset + arm)
                } else {
                    (center.y + inset - arm, center.y + inset)
                };
                let h_bar =
                    Rect::from_min_max(Pos2::new(h_min_x, h_min_y), Pos2::new(h_max_x, h_max_y));
                let v_bar =
                    Rect::from_min_max(Pos2::new(v_min_x, v_min_y), Pos2::new(v_max_x, v_max_y));
                clipped.rect_filled(h_bar.expand(shadow_expand), corner_r, shadow_col);
                clipped.rect_filled(v_bar.expand(shadow_expand), corner_r, shadow_col);
                clipped.rect_filled(h_bar, corner_r, SEL_ACCENT);
                clipped.rect_filled(v_bar, corner_r, SEL_ACCENT);
            }
            ResizeHandle::N | ResizeHandle::S | ResizeHandle::E | ResizeHandle::W => {
                let horiz = matches!(handle, ResizeHandle::N | ResizeHandle::S);
                if (horiz && !show_h_edges) || (!horiz && !show_v_edges) {
                    continue;
                }
                let long = (if is_active { 30.0 } else { 20.0 }) * ui_scale;
                let short = (3.0 * ui_scale).max(1.5);
                let size = if horiz {
                    Vec2::new(long, short)
                } else {
                    Vec2::new(short, long)
                };
                let center = clamped_handle_center(
                    handle,
                    sel_logical,
                    clip_bounds,
                    size.x * 0.5 + 1.5 * ui_scale,
                    size.y * 0.5 + 1.5 * ui_scale,
                );
                let pill = Rect::from_center_size(center, size);
                clipped.rect_filled(pill.expand(shadow_expand), corner_r, shadow_col);
                clipped.rect_filled(pill, corner_r, SEL_ACCENT);
            }
        }
    }
}
