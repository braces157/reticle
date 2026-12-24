use crate::capture::ScreenRect;
use crate::ui::theme;
use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2};

pub fn dim_color() -> Color32 {
    Color32::from_rgba_unmultiplied(4, 4, 8, 153)
}

pub const SEL_ACCENT: Color32 = theme::ACCENT_PICK;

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

pub fn paint_window_spotlight_frame(painter: &egui::Painter, target_log: Rect, canvas: Rect) {
    let touches_edge = target_log.left() <= canvas.left() + 2.0
        || target_log.top() <= canvas.top() + 2.0
        || target_log.right() >= canvas.right() - 2.0
        || target_log.bottom() >= canvas.bottom() - 2.0;
    let (radius, kind) = if touches_edge {
        (CornerRadius::ZERO, StrokeKind::Inside)
    } else {
        (CornerRadius::same(theme::RADIUS_MD), StrokeKind::Outside)
    };
    painter.rect_stroke(
        target_log,
        radius,
        Stroke::new(6.0, Color32::from_rgba_unmultiplied(255, 77, 46, 38)),
        kind,
    );
    painter.rect_stroke(target_log, radius, Stroke::new(2.0, SEL_ACCENT), kind);
}

pub fn paint_window_spotlight_tag(
    painter: &egui::Painter,
    target_log: Rect,
    target_phys: ScreenRect,
    canvas: Rect,
    raw_title: &str,
) {
    let display_name = clean_app_display_name(raw_title);
    let (monogram, badge_bg) = app_monogram_and_color(&display_name);
    let dims = format!("{} × {}", target_phys.width, target_phys.height);

    let title_galley = painter.layout_no_wrap(
        truncate_label(&display_name, 30),
        FontId::proportional(12.0),
        theme::TEXT_PRIMARY,
    );
    let dims_galley = painter.layout_no_wrap(dims, FontId::monospace(11.5), theme::TEXT_TERTIARY);

    let h = 28.0;
    let w = 4.0 + 20.0 + 8.0 + title_galley.size().x + 8.0 + dims_galley.size().x + 10.0;
    let y = if target_log.top() - 8.0 - h >= canvas.top() + 8.0 {
        target_log.top() - 8.0 - h
    } else {
        target_log.top() + 8.0
    };
    let x = target_log.left().clamp(
        canvas.left() + 8.0,
        (canvas.right() - w - 8.0).max(canvas.left() + 8.0),
    );
    let tag = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h));

    painter.rect_filled(
        tag,
        CornerRadius::same(theme::RADIUS_MD),
        theme::BG_OVERLAY_BAR,
    );
    painter.rect_stroke(
        tag,
        CornerRadius::same(theme::RADIUS_MD),
        Stroke::new(1.0, theme::BORDER_SUBTLE),
        StrokeKind::Inside,
    );

    let icon_rect = Rect::from_min_size(
        Pos2::new(tag.left() + 4.0, tag.top() + 4.0),
        Vec2::splat(20.0),
    );
    painter.rect_filled(icon_rect, CornerRadius::same(5), badge_bg);
    painter.text(
        icon_rect.center(),
        Align2::CENTER_CENTER,
        monogram,
        FontId::proportional(9.5),
        Color32::WHITE,
    );

    let title_x = icon_rect.right() + 8.0;
    painter.galley(
        Pos2::new(title_x, tag.center().y - title_galley.size().y * 0.5),
        title_galley.clone(),
        theme::TEXT_PRIMARY,
    );
    let dims_x = title_x + title_galley.size().x + 8.0;
    painter.galley(
        Pos2::new(dims_x, tag.center().y - dims_galley.size().y * 0.5),
        dims_galley,
        theme::TEXT_TERTIARY,
    );
}

pub fn paint_selection_size_tag(
    painter: &egui::Painter,
    sel_logical: Rect,
    sel_phys: ScreenRect,
    canvas: Rect,
    actions_rect: Option<Rect>,
) {
    let text = format!("{} × {}", sel_phys.width, sel_phys.height);
    let galley = painter.layout_no_wrap(text, FontId::monospace(11.5), Color32::WHITE);
    let h = 28.0;
    let w = galley.size().x + 20.0;

    let preferred_y = sel_logical.top() - 8.0 - h;
    let mut y = if preferred_y >= canvas.top() + 8.0 {
        preferred_y
    } else {
        sel_logical.top() + 8.0
    };
    let x = sel_logical.left().clamp(
        canvas.left() + 8.0,
        (canvas.right() - w - 8.0).max(canvas.left() + 8.0),
    );
    let mut tag = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h));
    if let Some(act) = actions_rect
        && tag.intersects(act.expand(4.0))
    {
        y = sel_logical.top() + 8.0;
        tag = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h));
    }

    painter.rect_filled(
        tag,
        CornerRadius::same(theme::RADIUS_MD),
        theme::BG_OVERLAY_BAR,
    );
    painter.rect_stroke(
        tag,
        CornerRadius::same(theme::RADIUS_MD),
        Stroke::new(1.0, theme::BORDER_SUBTLE),
        StrokeKind::Inside,
    );
    painter.galley(
        Pos2::new(tag.left() + 10.0, tag.center().y - galley.size().y * 0.5),
        galley,
        Color32::WHITE,
    );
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
