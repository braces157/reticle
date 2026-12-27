use crate::capture::ScreenRect;
use crate::ui::theme;
use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2};

pub fn dim_color() -> Color32 {
    Color32::from_rgba_unmultiplied(6, 6, 9, 143)
}

pub const SEL_ACCENT: Color32 = Color32::from_rgb(255, 77, 46); // #ff4d2e
const DIMS_SURFACE: Color32 = Color32::from_rgb(26, 26, 29); // #1a1a1d
const DIMS_BORDER: Color32 = Color32::from_rgba_premultiplied(20, 20, 20, 20);
const DIMS_TEXT: Color32 = Color32::from_rgb(228, 228, 231); // #e4e4e7

pub fn paint_dimmed_surround(painter: &egui::Painter, canvas: Rect, sel: Rect) {
    let top = Rect::from_min_max(canvas.min, Pos2::new(canvas.max.x, sel.top()));
    let bottom = Rect::from_min_max(Pos2::new(canvas.min.x, sel.bottom()), canvas.max);
    let left = Rect::from_min_max(
        Pos2::new(canvas.min.x, sel.top()),
        Pos2::new(sel.left(), sel.bottom()),
    );
    let right = Rect::from_min_max(
        Pos2::new(sel.right(), sel.top()),
        Pos2::new(canvas.max.x, sel.bottom()),
    );

    for r in [top, bottom, left, right] {
        if r.width() > 0.0 && r.height() > 0.0 {
            painter.rect_filled(r, 0.0, dim_color());
        }
    }
}

pub fn paint_window_spotlight_frame(
    painter: &egui::Painter,
    target_log: Rect,
    canvas: Rect,
    ui_scale: f32,
) {
    let edge = 2.0 * ui_scale;
    let touches_edge = target_log.left() <= canvas.left() + edge
        || target_log.top() <= canvas.top() + edge
        || target_log.right() >= canvas.right() - edge
        || target_log.bottom() >= canvas.bottom() - edge;
    let (radius, kind) = if touches_edge {
        (CornerRadius::ZERO, StrokeKind::Inside)
    } else {
        (
            CornerRadius::same((theme::RADIUS_MD as f32 * ui_scale).round().max(1.0) as u8),
            StrokeKind::Outside,
        )
    };
    painter.rect_stroke(
        target_log,
        radius,
        Stroke::new(
            6.0 * ui_scale,
            Color32::from_rgba_unmultiplied(255, 77, 46, 38),
        ),
        kind,
    );
    painter.rect_stroke(
        target_log,
        radius,
        Stroke::new((2.0 * ui_scale).max(1.0), SEL_ACCENT),
        kind,
    );
}

pub fn paint_window_spotlight_tag(
    painter: &egui::Painter,
    target_log: Rect,
    target_phys: ScreenRect,
    mon_canvas: Rect,
    raw_title: &str,
    ui_scale: f32,
) {
    let display_name = clean_app_display_name(raw_title);
    let (monogram, badge_bg) = app_monogram_and_color(&display_name);
    let dims = format!("{} × {}", target_phys.width, target_phys.height);

    let title_galley = painter.layout_no_wrap(
        truncate_label(&display_name, 30),
        FontId::proportional(12.0 * ui_scale),
        theme::TEXT_PRIMARY,
    );
    let dims_galley = painter.layout_no_wrap(
        dims,
        FontId::monospace(11.5 * ui_scale),
        theme::TEXT_TERTIARY,
    );

    let h = 28.0 * ui_scale;
    let pad_l = 4.0 * ui_scale;
    let icon_sz = 20.0 * ui_scale;
    let gap = 8.0 * ui_scale;
    let pad_r = 10.0 * ui_scale;
    let w = pad_l + icon_sz + gap + title_galley.size().x + gap + dims_galley.size().x + pad_r;
    let margin = 8.0 * ui_scale;
    let y = if target_log.top() - margin - h >= mon_canvas.top() + margin {
        target_log.top() - margin - h
    } else {
        target_log.top() + margin
    };
    let x = target_log.left().clamp(
        mon_canvas.left() + margin,
        (mon_canvas.right() - w - margin).max(mon_canvas.left() + margin),
    );
    let tag = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h));
    let radius = CornerRadius::same((theme::RADIUS_MD as f32 * ui_scale).round().max(1.0) as u8);

    painter.rect_filled(tag, radius, theme::BG_OVERLAY_BAR);
    painter.rect_stroke(
        tag,
        radius,
        Stroke::new((1.0 * ui_scale).max(0.75), theme::BORDER_SUBTLE),
        StrokeKind::Inside,
    );

    let icon_rect = Rect::from_min_size(
        Pos2::new(tag.left() + pad_l, tag.top() + pad_l),
        Vec2::splat(icon_sz),
    );
    painter.rect_filled(
        icon_rect,
        CornerRadius::same((5.0 * ui_scale).round().max(1.0) as u8),
        badge_bg,
    );
    painter.text(
        icon_rect.center(),
        Align2::CENTER_CENTER,
        monogram,
        FontId::proportional(9.5 * ui_scale),
        Color32::WHITE,
    );

    let title_x = icon_rect.right() + gap;
    painter.galley(
        Pos2::new(title_x, tag.center().y - title_galley.size().y * 0.5),
        title_galley.clone(),
        theme::TEXT_PRIMARY,
    );
    let dims_x = title_x + title_galley.size().x + gap;
    painter.galley(
        Pos2::new(dims_x, tag.center().y - dims_galley.size().y * 0.5),
        dims_galley,
        theme::TEXT_TERTIARY,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn paint_selection_size_tag(
    painter: &egui::Painter,
    sel_dp: Rect,
    sel_phys: ScreenRect,
    mon_dp: Rect,
    mon_canvas_origin: Pos2,
    ui_scale: f32,
    chrome: crate::snip::state::OverlayChrome,
    resizing: bool,
) {
    let text = format!("{} × {}", sel_phys.width, sel_phys.height);
    let fg = if resizing { Color32::WHITE } else { DIMS_TEXT };
    let galley = painter.layout_no_wrap(text, FontId::monospace(11.0 * ui_scale), fg);
    let pad_dp = Vec2::new(6.0, 4.0);
    let w_dp = galley.size().x / ui_scale + pad_dp.x * 2.0;
    let h_dp = galley.size().y / ui_scale + pad_dp.y * 2.0;

    let min_outside = if chrome.over {
        chrome.min
    } else {
        mon_dp.top() + 4.0
    };
    let outside = sel_dp.top() - 26.0 >= min_outside;
    let max_x = (mon_dp.right() - w_dp - 4.0).max(mon_dp.left() + 4.0);
    let x = if outside {
        sel_dp.left()
    } else {
        sel_dp.left() + 8.0
    }
    .clamp(mon_dp.left() + 4.0, max_x);
    let bar_center = mon_dp.center().x;
    let y = if outside {
        sel_dp.top() - 26.0
    } else if chrome.over && !chrome.low && x + w_dp > bar_center - 260.0 {
        chrome.top + 48.0
    } else {
        sel_dp.top() + 8.0
    };
    let tag = Rect::from_min_size(
        mon_canvas_origin + Vec2::new(x, y) * ui_scale,
        Vec2::new(w_dp, h_dp) * ui_scale,
    );
    let radius = CornerRadius::same((5.0 * ui_scale).round().max(1.0) as u8);

    painter.rect_filled(
        tag.translate(Vec2::new(0.0, 2.0 * ui_scale)),
        radius,
        Color32::from_black_alpha(76),
    );
    painter.rect_filled(tag, radius, DIMS_SURFACE);
    painter.rect_stroke(
        tag,
        radius,
        Stroke::new((1.0 * ui_scale).max(0.75), DIMS_BORDER),
        StrokeKind::Inside,
    );
    painter.galley(tag.min + pad_dp * ui_scale, galley, fg);
}

fn clean_app_display_name(raw_title: &str) -> String {
    let trimmed = raw_title.trim();
    if trimmed.is_empty() {
        return "Window".to_string();
    }
    if let Some((_, tail)) = trimmed.rsplit_once(" - ") {
        let app = tail.trim();
        if !app.is_empty() && app.chars().count() <= 26 {
            return app.to_string();
        }
    }
    trimmed.to_string()
}

fn app_monogram_and_color(app_name: &str) -> (String, Color32) {
    let lower = app_name.to_ascii_lowercase();
    if lower.contains("visual studio code") || lower == "code" {
        return ("VS".to_string(), Color32::from_rgb(31, 111, 235));
    }
    if lower.contains("chrome") {
        return ("CH".to_string(), Color32::from_rgb(37, 99, 235));
    }
    if lower.contains("edge") {
        return ("ED".to_string(), Color32::from_rgb(14, 165, 233));
    }
    if lower.contains("firefox") {
        return ("FF".to_string(), Color32::from_rgb(234, 88, 12));
    }
    if lower.contains("terminal") || lower.contains("powershell") || lower.contains("cmd") {
        return ("TR".to_string(), Color32::from_rgb(51, 65, 85));
    }
    if lower.contains("display") || lower.contains("full screen") || lower.contains("desktop") {
        return ("DS".to_string(), Color32::from_rgb(39, 39, 48));
    }
    if lower.contains("taskbar") {
        return ("TB".to_string(), Color32::from_rgb(39, 39, 48));
    }

    let words: Vec<&str> = app_name.split_whitespace().collect();
    let mono = if words.len() >= 2 {
        let a = words[0].chars().next().unwrap_or('W');
        let b = words[1].chars().next().unwrap_or('N');
        format!("{a}{b}").to_ascii_uppercase()
    } else {
        app_name
            .chars()
            .filter(|c| c.is_alphanumeric())
            .take(2)
            .collect::<String>()
            .to_ascii_uppercase()
    };
    let mono = if mono.is_empty() {
        "WN".to_string()
    } else {
        mono
    };
    let palette = [
        Color32::from_rgb(31, 111, 235),
        Color32::from_rgb(99, 102, 241),
        Color32::from_rgb(14, 165, 233),
        Color32::from_rgb(16, 185, 129),
        Color32::from_rgb(217, 119, 6),
    ];
    let hash = app_name.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(b as usize)
    });
    (mono, palette[hash % palette.len()])
}

fn truncate_label(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_label_handles_unicode_cleanly() {
        assert_eq!(truncate_label("Short", 10), "Short");
        assert_eq!(truncate_label("日本語ウィンドウタイトル", 5), "日本語ウィ…");
    }

    #[test]
    fn app_monogram_extracts_clean_app_badge() {
        assert_eq!(
            clean_app_display_name("main.rs - reticle - Visual Studio Code"),
            "Visual Studio Code"
        );
        let (mono, _) = app_monogram_and_color("Visual Studio Code");
        assert_eq!(mono, "VS");
    }
}
