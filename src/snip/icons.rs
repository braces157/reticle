use crate::ui::theme;
use egui::{Color32, CornerRadius, Pos2, Rect, Stroke, StrokeKind, Vec2};

pub(crate) fn paint_area_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    let b = Rect::from_center_size(c, Vec2::splat(13.0));
    let arm = 3.5;
    p.line_segment([b.left_top(), b.left_top() + Vec2::new(arm, 0.0)], s);
    p.line_segment([b.left_top(), b.left_top() + Vec2::new(0.0, arm)], s);
    p.line_segment([b.right_top(), b.right_top() + Vec2::new(-arm, 0.0)], s);
    p.line_segment([b.right_top(), b.right_top() + Vec2::new(0.0, arm)], s);
    p.line_segment([b.left_bottom(), b.left_bottom() + Vec2::new(arm, 0.0)], s);
    p.line_segment([b.left_bottom(), b.left_bottom() + Vec2::new(0.0, -arm)], s);
    p.line_segment(
        [b.right_bottom(), b.right_bottom() + Vec2::new(-arm, 0.0)],
        s,
    );
    p.line_segment(
        [b.right_bottom(), b.right_bottom() + Vec2::new(0.0, -arm)],
        s,
    );
}

pub(super) fn paint_window_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    let b = Rect::from_center_size(c, Vec2::new(14.0, 12.0));
    p.rect_stroke(b, CornerRadius::same(2), s, StrokeKind::Middle);
    let y = b.top() + 3.8;
    p.line_segment([Pos2::new(b.left(), y), Pos2::new(b.right(), y)], s);
}

pub(super) fn paint_monitor_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    let b = Rect::from_center_size(c + Vec2::new(0.0, -1.5), Vec2::new(14.0, 9.5));
    p.rect_stroke(b, CornerRadius::same(2), s, StrokeKind::Middle);
    p.line_segment(
        [Pos2::new(c.x, b.bottom()), Pos2::new(c.x, b.bottom() + 3.0)],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 3.5, b.bottom() + 3.0),
            Pos2::new(c.x + 3.5, b.bottom() + 3.0),
        ],
        s,
    );
}

pub(super) fn paint_all_displays_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let r1 = Rect::from_center_size(c + Vec2::new(-2.8, -1.8), Vec2::new(9.0, 6.8));
    let r2 = Rect::from_center_size(c + Vec2::new(2.8, 1.8), Vec2::new(9.0, 6.8));
    p.rect_stroke(r1, CornerRadius::same(1), s, StrokeKind::Middle);
    p.rect_filled(r2, CornerRadius::same(1), theme::BG_OVERLAY_BAR);
    p.rect_stroke(r2, CornerRadius::same(1), s, StrokeKind::Middle);
}

pub(super) fn paint_stopwatch_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let body = c + Vec2::new(0.0, 1.0);
    p.circle_stroke(body, 6.0, s);
    p.line_segment([body, body + Vec2::new(0.0, -3.2)], s);
    p.line_segment([body, body + Vec2::new(2.2, 1.8)], s);
    p.line_segment(
        [
            Pos2::new(c.x - 2.4, c.y - 7.0),
            Pos2::new(c.x + 2.4, c.y - 7.0),
        ],
        s,
    );
}

pub(crate) fn paint_close_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    let r = 4.6;
    p.line_segment(
        [Pos2::new(c.x - r, c.y - r), Pos2::new(c.x + r, c.y + r)],
        s,
    );
    p.line_segment(
        [Pos2::new(c.x + r, c.y - r), Pos2::new(c.x - r, c.y + r)],
        s,
    );
}

pub(crate) fn paint_pin_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    p.line_segment(
        [
            Pos2::new(c.x - 3.2, c.y - 5.5),
            Pos2::new(c.x + 3.2, c.y - 5.5),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 2.3, c.y - 5.2),
            Pos2::new(c.x - 3.0, c.y + 0.5),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x + 2.3, c.y - 5.2),
            Pos2::new(c.x + 3.0, c.y + 0.5),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 4.6, c.y + 0.8),
            Pos2::new(c.x + 4.6, c.y + 0.8),
        ],
        s,
    );
    p.line_segment([Pos2::new(c.x, c.y + 1.0), Pos2::new(c.x, c.y + 6.2)], s);
}

pub(crate) fn paint_download_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    p.line_segment([Pos2::new(c.x, c.y - 6.0), Pos2::new(c.x, c.y + 2.2)], s);
    p.line_segment(
        [Pos2::new(c.x - 3.8, c.y - 1.5), Pos2::new(c.x, c.y + 2.5)],
        s,
    );
    p.line_segment(
        [Pos2::new(c.x + 3.8, c.y - 1.5), Pos2::new(c.x, c.y + 2.5)],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 5.5, c.y + 6.0),
            Pos2::new(c.x + 5.5, c.y + 6.0),
        ],
        s,
    );
}

pub(super) fn paint_text_scan_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    paint_area_icon(p, c, fg);
    let s = Stroke::new(1.4, fg);
    p.line_segment(
        [
            Pos2::new(c.x - 3.2, c.y - 1.5),
            Pos2::new(c.x + 3.2, c.y - 1.5),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 3.2, c.y + 1.8),
            Pos2::new(c.x + 1.4, c.y + 1.8),
        ],
        s,
    );
}

pub(super) fn paint_translate_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.4, fg);
    p.line_segment(
        [
            Pos2::new(c.x - 6.5, c.y - 4.0),
            Pos2::new(c.x - 0.5, c.y - 4.0),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 3.5, c.y - 6.0),
            Pos2::new(c.x - 3.5, c.y - 4.0),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 5.2, c.y - 3.8),
            Pos2::new(c.x - 1.2, c.y + 1.8),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 1.8, c.y - 3.8),
            Pos2::new(c.x - 5.8, c.y + 1.8),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x + 0.5, c.y + 6.0),
            Pos2::new(c.x + 3.5, c.y - 1.0),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x + 6.5, c.y + 6.0),
            Pos2::new(c.x + 3.5, c.y - 1.0),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x + 1.6, c.y + 3.6),
            Pos2::new(c.x + 5.4, c.y + 3.6),
        ],
        s,
    );
}

pub(super) fn paint_sparkle_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let r = 6.2;
    let m = 1.8;
    let pts = [
        Pos2::new(c.x, c.y - r),
        Pos2::new(c.x + m, c.y - m),
        Pos2::new(c.x + r, c.y),
        Pos2::new(c.x + m, c.y + m),
        Pos2::new(c.x, c.y + r),
        Pos2::new(c.x - m, c.y + m),
        Pos2::new(c.x - r, c.y),
        Pos2::new(c.x - m, c.y - m),
    ];
    for i in 0..pts.len() {
        p.line_segment([pts[i], pts[(i + 1) % pts.len()]], s);
    }
}

pub(crate) fn paint_ask_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let bubble = Rect::from_center_size(c + Vec2::new(0.0, -1.0), Vec2::new(12.5, 9.5));
    p.rect_stroke(bubble, CornerRadius::same(3), s, StrokeKind::Middle);
    p.line_segment(
        [
            Pos2::new(c.x - 2.6, bubble.bottom()),
            Pos2::new(c.x - 4.2, bubble.bottom() + 2.8),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 4.2, bubble.bottom() + 2.8),
            Pos2::new(c.x + 0.4, bubble.bottom()),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 3.0, c.y - 1.0),
            Pos2::new(c.x + 3.0, c.y - 1.0),
        ],
        Stroke::new(1.3, fg),
    );
}

pub(crate) fn paint_copy_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let front = Rect::from_center_size(c + Vec2::new(1.6, 1.6), Vec2::splat(9.0));
    p.rect_stroke(front, CornerRadius::same(2), s, StrokeKind::Middle);
    let back = Rect::from_center_size(c + Vec2::new(-1.8, -1.8), Vec2::splat(9.0));
    p.line_segment([back.left_top(), Pos2::new(back.right(), back.top())], s);
    p.line_segment([back.left_top(), Pos2::new(back.left(), back.bottom())], s);
    p.line_segment(
        [
            Pos2::new(back.left(), back.bottom()),
            Pos2::new(front.left(), back.bottom()),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(back.right(), back.top()),
            Pos2::new(back.right(), front.top()),
        ],
        s,
    );
}

pub(super) fn paint_rect_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let b = Rect::from_center_size(c, Vec2::new(13.0, 9.5));
    p.rect_stroke(
        b,
        CornerRadius::same(2),
        Stroke::new(1.6, fg),
        StrokeKind::Middle,
    );
}

pub(super) fn paint_arrow_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.7, fg);
    let a = c + Vec2::new(-5.0, 5.0);
    let b = c + Vec2::new(5.0, -5.0);
    p.line_segment([a, b], s);
    p.line_segment([b, b + Vec2::new(-5.8, 0.0)], s);
    p.line_segment([b, b + Vec2::new(0.0, 5.8)], s);
}

pub(super) fn paint_pen_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    let pts = [
        c + Vec2::new(-6.2, 4.2),
        c + Vec2::new(-2.4, -2.6),
        c + Vec2::new(1.4, 2.2),
        c + Vec2::new(6.2, -4.0),
    ];
    for w in pts.windows(2) {
        p.line_segment([w[0], w[1]], s);
    }
}

pub(crate) fn paint_highlight_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let pts = [
        c + Vec2::new(1.5, -6.0),
        c + Vec2::new(5.8, -1.7),
        c + Vec2::new(-1.8, 5.8),
        c + Vec2::new(-5.8, 5.8),
        c + Vec2::new(-5.8, 1.8),
    ];
    for i in 0..pts.len() {
        p.line_segment([pts[i], pts[(i + 1) % pts.len()]], s);
    }
}

pub(super) fn paint_mosaic_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let b = Rect::from_center_size(c, Vec2::splat(13.0));
    p.rect_stroke(b, CornerRadius::same(2), s, StrokeKind::Middle);
    for step in [-3.0f32, 0.0, 3.0] {
        p.circle_filled(Pos2::new(c.x + step, c.y), 0.9, fg);
        p.circle_filled(Pos2::new(c.x, c.y + step), 0.9, fg);
    }
}

pub(super) fn paint_text_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    p.line_segment(
        [
            Pos2::new(c.x - 5.2, c.y - 5.5),
            Pos2::new(c.x + 5.2, c.y - 5.5),
        ],
        s,
    );
    p.line_segment([Pos2::new(c.x, c.y - 5.5), Pos2::new(c.x, c.y + 5.8)], s);
    p.line_segment(
        [
            Pos2::new(c.x - 2.6, c.y + 5.8),
            Pos2::new(c.x + 2.6, c.y + 5.8),
        ],
        s,
    );
}

pub(super) fn paint_undo_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    p.line_segment([c + Vec2::new(-5.5, -1.5), c + Vec2::new(2.5, -1.5)], s);
    p.line_segment([c + Vec2::new(-5.5, -1.5), c + Vec2::new(-2.0, -5.0)], s);
    p.line_segment([c + Vec2::new(-5.5, -1.5), c + Vec2::new(-2.0, 2.0)], s);
    p.line_segment([c + Vec2::new(2.5, -1.5), c + Vec2::new(5.2, 0.8)], s);
    p.line_segment([c + Vec2::new(5.2, 0.8), c + Vec2::new(5.2, 3.5)], s);
    p.line_segment([c + Vec2::new(5.2, 3.5), c + Vec2::new(2.2, 5.2)], s);
    p.line_segment([c + Vec2::new(2.2, 5.2), c + Vec2::new(-0.5, 5.2)], s);
}

pub(super) fn paint_redo_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    p.line_segment([c + Vec2::new(5.5, -1.5), c + Vec2::new(-2.5, -1.5)], s);
    p.line_segment([c + Vec2::new(5.5, -1.5), c + Vec2::new(2.0, -5.0)], s);
    p.line_segment([c + Vec2::new(5.5, -1.5), c + Vec2::new(2.0, 2.0)], s);
    p.line_segment([c + Vec2::new(-2.5, -1.5), c + Vec2::new(-5.2, 0.8)], s);
    p.line_segment([c + Vec2::new(-5.2, 0.8), c + Vec2::new(-5.2, 3.5)], s);
    p.line_segment([c + Vec2::new(-5.2, 3.5), c + Vec2::new(-2.2, 5.2)], s);
    p.line_segment([c + Vec2::new(-2.2, 5.2), c + Vec2::new(0.5, 5.2)], s);
}

pub(crate) fn paint_camera_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let body = Rect::from_center_size(c + Vec2::new(0.0, 1.0), Vec2::new(14.0, 9.5));
    p.rect_stroke(body, CornerRadius::same(2), s, StrokeKind::Middle);
    p.line_segment(
        [
            Pos2::new(c.x - 3.6, body.top()),
            Pos2::new(c.x - 2.3, body.top() - 2.4),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 2.3, body.top() - 2.4),
            Pos2::new(c.x + 2.3, body.top() - 2.4),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x + 2.3, body.top() - 2.4),
            Pos2::new(c.x + 3.6, body.top()),
        ],
        s,
    );
    p.circle_stroke(body.center(), 2.6, s);
}

pub(crate) fn paint_video_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let body = Rect::from_center_size(c + Vec2::new(-2.0, 0.0), Vec2::new(9.5, 8.8));
    p.rect_stroke(body, CornerRadius::same(2), s, StrokeKind::Middle);
    let tip_top = Pos2::new(body.right() + 4.2, c.y - 3.2);
    let tip_bot = Pos2::new(body.right() + 4.2, c.y + 3.2);
    p.line_segment([Pos2::new(body.right(), c.y - 1.5), tip_top], s);
    p.line_segment([tip_top, tip_bot], s);
    p.line_segment([tip_bot, Pos2::new(body.right(), c.y + 1.5)], s);
}

pub(crate) fn paint_speaker_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let pts = [
        c + Vec2::new(-6.0, -2.2),
        c + Vec2::new(-3.2, -2.2),
        c + Vec2::new(0.2, -5.0),
        c + Vec2::new(0.2, 5.0),
        c + Vec2::new(-3.2, 2.2),
        c + Vec2::new(-6.0, 2.2),
    ];
    for i in 0..pts.len() {
        p.line_segment([pts[i], pts[(i + 1) % pts.len()]], s);
    }
    for (r, dy) in [(3.0f32, 2.4f32), (5.5f32, 4.4f32)] {
        let a = c + Vec2::new(r * 0.85, -dy);
        let m = c + Vec2::new(r * 1.15, 0.0);
        let b = c + Vec2::new(r * 0.85, dy);
        p.line_segment([a, m], s);
        p.line_segment([m, b], s);
    }
}

pub(crate) fn paint_speaker_muted_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let pts = [
        c + Vec2::new(-6.0, -2.2),
        c + Vec2::new(-3.2, -2.2),
        c + Vec2::new(0.2, -5.0),
        c + Vec2::new(0.2, 5.0),
        c + Vec2::new(-3.2, 2.2),
        c + Vec2::new(-6.0, 2.2),
    ];
    for i in 0..pts.len() {
        p.line_segment([pts[i], pts[(i + 1) % pts.len()]], s);
    }
    p.line_segment([c + Vec2::new(2.4, -2.2), c + Vec2::new(6.2, 2.2)], s);
    p.line_segment([c + Vec2::new(6.2, -2.2), c + Vec2::new(2.4, 2.2)], s);
}

pub(crate) fn paint_mic_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let capsule = Rect::from_center_size(c + Vec2::new(0.0, -2.2), Vec2::new(4.8, 7.6));
    p.rect_stroke(capsule, CornerRadius::same(3), s, StrokeKind::Middle);
    let cradle_l = c + Vec2::new(-4.8, -1.0);
    let cradle_bl = c + Vec2::new(-4.4, 2.2);
    let cradle_bm = c + Vec2::new(0.0, 3.8);
    let cradle_br = c + Vec2::new(4.4, 2.2);
    let cradle_r = c + Vec2::new(4.8, -1.0);
    p.line_segment([cradle_l, cradle_bl], s);
    p.line_segment([cradle_bl, cradle_bm], s);
    p.line_segment([cradle_bm, cradle_br], s);
    p.line_segment([cradle_br, cradle_r], s);
    p.line_segment([cradle_bm, c + Vec2::new(0.0, 6.2)], s);
    p.line_segment([c + Vec2::new(-2.8, 6.2), c + Vec2::new(2.8, 6.2)], s);
}

pub(crate) fn paint_mic_muted_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    paint_mic_icon(p, c, fg);
    let slash = Stroke::new(1.6, fg);
    p.line_segment([c + Vec2::new(-5.8, -5.8), c + Vec2::new(5.8, 5.8)], slash);
}

pub(crate) fn paint_gear_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    p.circle_stroke(c, 4.4, s);
    p.circle_stroke(c, 1.8, s);
    for i in 0..8 {
        let angle = i as f32 * std::f32::consts::FRAC_PI_4;
        let dir = Vec2::new(angle.cos(), angle.sin());
        p.line_segment([c + dir * 4.4, c + dir * 6.5], s);
    }
}

pub(crate) fn paint_pause_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let left = Rect::from_center_size(c + Vec2::new(-2.8, 0.0), Vec2::new(2.6, 10.0));
    let right = Rect::from_center_size(c + Vec2::new(2.8, 0.0), Vec2::new(2.6, 10.0));
    p.rect_filled(left, CornerRadius::same(1), fg);
    p.rect_filled(right, CornerRadius::same(1), fg);
}

pub(crate) fn paint_play_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let pts = vec![
        c + Vec2::new(-3.2, -5.0),
        c + Vec2::new(4.8, 0.0),
        c + Vec2::new(-3.2, 5.0),
    ];
    p.add(egui::Shape::convex_polygon(pts, fg, Stroke::NONE));
}

pub(crate) fn paint_stop_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let b = Rect::from_center_size(c, Vec2::splat(8.5));
    p.rect_filled(b, CornerRadius::same(2), fg);
}
