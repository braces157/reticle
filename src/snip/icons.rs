use egui::{Color32, CornerRadius, Pos2, Rect, Stroke, StrokeKind, Vec2};

#[inline]
fn g(c: Pos2, x: f32, y: f32) -> Pos2 {
    let s = 16.0 / 24.0;
    Pos2::new(c.x + (x - 12.0) * s, c.y + (y - 12.0) * s)
}

#[inline]
fn polyline(p: &egui::Painter, c: Pos2, pts: &[(f32, f32)], stroke: Stroke) {
    for w in pts.windows(2) {
        p.line_segment([g(c, w[0].0, w[0].1), g(c, w[1].0, w[1].1)], stroke);
    }
}

#[inline]
fn icon_stroke(fg: Color32) -> Stroke {
    Stroke::new(1.25, fg)
}

pub(crate) fn paint_area_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    polyline(p, c, &[(3.0, 7.0), (3.0, 5.0), (5.0, 3.0), (7.0, 3.0)], s);
    polyline(
        p,
        c,
        &[(17.0, 3.0), (19.0, 3.0), (21.0, 5.0), (21.0, 7.0)],
        s,
    );
    polyline(
        p,
        c,
        &[(21.0, 17.0), (21.0, 19.0), (19.0, 21.0), (17.0, 21.0)],
        s,
    );
    polyline(
        p,
        c,
        &[(7.0, 21.0), (5.0, 21.0), (3.0, 19.0), (3.0, 17.0)],
        s,
    );
}

pub(super) fn paint_window_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    let b = Rect::from_min_max(g(c, 2.0, 4.0), g(c, 22.0, 20.0));
    p.rect_stroke(b, CornerRadius::same(2), s, StrokeKind::Middle);
    p.line_segment([g(c, 2.0, 9.0), g(c, 22.0, 9.0)], s);
}

pub(super) fn paint_monitor_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    let b = Rect::from_min_max(g(c, 2.0, 3.0), g(c, 22.0, 17.0));
    p.rect_stroke(b, CornerRadius::same(2), s, StrokeKind::Middle);
    p.line_segment([g(c, 12.0, 17.0), g(c, 12.0, 21.0)], s);
    p.line_segment([g(c, 8.0, 21.0), g(c, 16.0, 21.0)], s);
}

pub(super) fn paint_all_displays_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    let r1 = Rect::from_min_max(g(c, 2.0, 5.0), g(c, 11.0, 13.0));
    let r2 = Rect::from_min_max(g(c, 13.0, 5.0), g(c, 22.0, 13.0));
    p.rect_stroke(r1, CornerRadius::same(1), s, StrokeKind::Middle);
    p.rect_stroke(r2, CornerRadius::same(1), s, StrokeKind::Middle);
    p.line_segment([g(c, 6.5, 13.0), g(c, 6.5, 17.0)], s);
    p.line_segment([g(c, 17.5, 13.0), g(c, 17.5, 17.0)], s);
    p.line_segment([g(c, 4.5, 17.0), g(c, 8.5, 17.0)], s);
    p.line_segment([g(c, 15.5, 17.0), g(c, 19.5, 17.0)], s);
}

pub(super) fn paint_stopwatch_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    p.line_segment([g(c, 10.0, 2.0), g(c, 14.0, 2.0)], s);
    p.circle_stroke(g(c, 12.0, 14.0), 8.0 * (16.0 / 24.0), s);
    p.line_segment([g(c, 12.0, 14.0), g(c, 15.0, 11.0)], s);
}

pub(super) fn paint_sliders_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    p.line_segment([g(c, 21.0, 4.0), g(c, 14.0, 4.0)], s);
    p.line_segment([g(c, 10.0, 4.0), g(c, 3.0, 4.0)], s);
    p.line_segment([g(c, 14.0, 2.0), g(c, 14.0, 6.0)], s);
    p.line_segment([g(c, 21.0, 12.0), g(c, 12.0, 12.0)], s);
    p.line_segment([g(c, 8.0, 12.0), g(c, 3.0, 12.0)], s);
    p.line_segment([g(c, 8.0, 10.0), g(c, 8.0, 14.0)], s);
    p.line_segment([g(c, 21.0, 20.0), g(c, 16.0, 20.0)], s);
    p.line_segment([g(c, 12.0, 20.0), g(c, 3.0, 20.0)], s);
    p.line_segment([g(c, 16.0, 18.0), g(c, 16.0, 22.0)], s);
}

pub(super) fn paint_enter_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.15, fg);
    let sc = 12.0 / 24.0;
    let pt = |x: f32, y: f32| Pos2::new(c.x + (x - 12.0) * sc, c.y + (y - 12.0) * sc);
    p.line_segment([pt(20.0, 4.0), pt(20.0, 11.0)], s);
    p.line_segment([pt(20.0, 11.0), pt(16.5, 14.5)], s);
    p.line_segment([pt(16.5, 14.5), pt(4.0, 14.5)], s);
    p.line_segment([pt(9.0, 10.0), pt(4.0, 14.5)], s);
    p.line_segment([pt(4.0, 14.5), pt(9.0, 19.5)], s);
}

pub(super) fn paint_dot_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    p.circle_filled(c, 4.0, fg);
}

pub(crate) fn paint_close_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    p.line_segment([g(c, 18.0, 6.0), g(c, 6.0, 18.0)], s);
    p.line_segment([g(c, 6.0, 6.0), g(c, 18.0, 18.0)], s);
}

pub(crate) fn paint_pin_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    p.line_segment([g(c, 12.0, 17.0), g(c, 12.0, 22.0)], s);
    polyline(
        p,
        c,
        &[
            (9.0, 6.5),
            (9.0, 10.8),
            (6.0, 13.5),
            (5.0, 15.2),
            (5.0, 16.5),
            (19.0, 16.5),
            (19.0, 15.2),
            (18.0, 13.5),
            (15.0, 10.8),
            (15.0, 6.5),
        ],
        s,
    );
    let head = Rect::from_min_max(g(c, 7.0, 2.5), g(c, 17.0, 6.5));
    p.rect_stroke(head, CornerRadius::same(2), s, StrokeKind::Middle);
}

pub(crate) fn paint_download_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    p.line_segment([g(c, 12.0, 15.0), g(c, 12.0, 3.0)], s);
    polyline(p, c, &[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)], s);
    polyline(
        p,
        c,
        &[
            (3.0, 15.0),
            (3.0, 19.0),
            (5.0, 21.0),
            (19.0, 21.0),
            (21.0, 19.0),
            (21.0, 15.0),
        ],
        s,
    );
}

pub(super) fn paint_scroll_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    polyline(p, c, &[(7.0, 5.0), (12.0, 10.0), (17.0, 5.0)], s);
    polyline(p, c, &[(7.0, 12.0), (12.0, 17.0), (17.0, 12.0)], s);
    p.line_segment([g(c, 5.0, 21.0), g(c, 19.0, 21.0)], s);
}

pub(super) fn paint_text_scan_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    paint_area_icon(p, c, fg);
    let s = icon_stroke(fg);
    p.line_segment([g(c, 7.0, 8.5), g(c, 17.0, 8.5)], s);
    p.line_segment([g(c, 7.0, 12.0), g(c, 17.0, 12.0)], s);
    p.line_segment([g(c, 7.0, 15.5), g(c, 13.0, 15.5)], s);
}

pub(super) fn paint_translate_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    p.line_segment([g(c, 2.0, 5.0), g(c, 14.0, 5.0)], s);
    p.line_segment([g(c, 7.0, 2.0), g(c, 8.0, 2.0)], s);
    polyline(p, c, &[(12.0, 5.0), (10.0, 11.0), (4.0, 14.0)], s);
    polyline(p, c, &[(5.0, 8.0), (11.0, 14.0)], s);
    polyline(p, c, &[(12.0, 22.0), (17.0, 12.0), (22.0, 22.0)], s);
    p.line_segment([g(c, 14.0, 18.0), g(c, 20.0, 18.0)], s);
}

pub(super) fn paint_explain_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    let bulb_c = g(c, 12.0, 8.5);
    p.circle_stroke(bulb_c, 5.6 * (16.0 / 24.0), s);
    p.line_segment([g(c, 9.0, 18.0), g(c, 15.0, 18.0)], s);
    p.line_segment([g(c, 10.0, 21.5), g(c, 14.0, 21.5)], s);
    p.line_segment([g(c, 9.5, 14.0), g(c, 9.5, 18.0)], s);
    p.line_segment([g(c, 14.5, 14.0), g(c, 14.5, 18.0)], s);
}

pub(crate) fn paint_ask_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    polyline(
        p,
        c,
        &[
            (3.0, 5.0),
            (5.0, 3.0),
            (19.0, 3.0),
            (21.0, 5.0),
            (21.0, 15.0),
            (19.0, 17.0),
            (7.0, 17.0),
            (3.0, 21.0),
            (3.0, 5.0),
        ],
        s,
    );
}

pub(crate) fn paint_copy_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    let front = Rect::from_min_max(g(c, 8.0, 8.0), g(c, 22.0, 22.0));
    p.rect_stroke(front, CornerRadius::same(2), s, StrokeKind::Middle);
    polyline(
        p,
        c,
        &[
            (4.0, 16.0),
            (2.0, 14.0),
            (2.0, 4.0),
            (4.0, 2.0),
            (14.0, 2.0),
            (16.0, 4.0),
        ],
        s,
    );
}

pub(super) fn paint_rect_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let b = Rect::from_min_max(g(c, 4.0, 4.0), g(c, 20.0, 20.0));
    p.rect_stroke(
        b,
        CornerRadius::same(2),
        icon_stroke(fg),
        StrokeKind::Middle,
    );
}

pub(super) fn paint_arrow_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    p.line_segment([g(c, 7.0, 17.0), g(c, 17.0, 7.0)], s);
    polyline(p, c, &[(8.0, 7.0), (17.0, 7.0), (17.0, 16.0)], s);
}

pub(super) fn paint_pen_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    polyline(
        p,
        c,
        &[
            (17.5, 3.0),
            (21.0, 6.5),
            (7.5, 20.0),
            (2.5, 21.5),
            (4.0, 16.5),
            (17.5, 3.0),
        ],
        s,
    );
    p.line_segment([g(c, 15.0, 5.5), g(c, 18.5, 9.0)], s);
}

pub(crate) fn paint_highlight_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    polyline(
        p,
        c,
        &[
            (9.0, 11.0),
            (3.0, 17.0),
            (3.0, 20.0),
            (12.0, 20.0),
            (15.0, 17.0),
        ],
        s,
    );
    polyline(
        p,
        c,
        &[(22.0, 12.0), (16.5, 17.5), (8.5, 9.5), (14.0, 4.0)],
        s,
    );
}

pub(super) fn paint_mosaic_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    let b = Rect::from_min_max(g(c, 3.0, 3.0), g(c, 21.0, 21.0));
    p.rect_stroke(b, CornerRadius::same(2), s, StrokeKind::Middle);
    p.line_segment([g(c, 3.0, 9.0), g(c, 21.0, 9.0)], s);
    p.line_segment([g(c, 3.0, 15.0), g(c, 21.0, 15.0)], s);
    p.line_segment([g(c, 9.0, 3.0), g(c, 9.0, 21.0)], s);
    p.line_segment([g(c, 15.0, 3.0), g(c, 15.0, 21.0)], s);
}

pub(super) fn paint_text_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    polyline(p, c, &[(4.0, 7.0), (4.0, 4.0), (20.0, 4.0), (20.0, 7.0)], s);
    p.line_segment([g(c, 12.0, 4.0), g(c, 12.0, 20.0)], s);
    p.line_segment([g(c, 9.0, 20.0), g(c, 15.0, 20.0)], s);
}

pub(super) fn paint_undo_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    polyline(p, c, &[(9.0, 14.0), (4.0, 9.0), (9.0, 4.0)], s);
    polyline(
        p,
        c,
        &[
            (4.0, 9.0),
            (14.5, 9.0),
            (18.5, 10.6),
            (20.0, 14.5),
            (18.5, 18.4),
            (14.5, 20.0),
            (11.0, 20.0),
        ],
        s,
    );
}

pub(super) fn paint_redo_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    polyline(p, c, &[(15.0, 14.0), (20.0, 9.0), (15.0, 4.0)], s);
    polyline(
        p,
        c,
        &[
            (20.0, 9.0),
            (9.5, 9.0),
            (5.5, 10.6),
            (4.0, 14.5),
            (5.5, 18.4),
            (9.5, 20.0),
            (13.0, 20.0),
        ],
        s,
    );
}

pub(crate) fn paint_camera_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    polyline(
        p,
        c,
        &[
            (14.5, 4.0),
            (9.5, 4.0),
            (7.0, 7.0),
            (4.0, 7.0),
            (2.0, 9.0),
            (2.0, 18.0),
            (4.0, 20.0),
            (20.0, 20.0),
            (22.0, 18.0),
            (22.0, 9.0),
            (20.0, 7.0),
            (17.0, 7.0),
            (14.5, 4.0),
        ],
        s,
    );
    p.circle_stroke(g(c, 12.0, 13.0), 3.0 * (16.0 / 24.0), s);
}

pub(crate) fn paint_video_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = icon_stroke(fg);
    let body = Rect::from_min_max(g(c, 2.0, 6.0), g(c, 16.0, 18.0));
    p.rect_stroke(body, CornerRadius::same(2), s, StrokeKind::Middle);
    polyline(
        p,
        c,
        &[(16.0, 10.5), (22.0, 7.2), (22.0, 16.8), (16.0, 13.0)],
        s,
    );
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
