use crate::ui::theme;
use egui::text::{LayoutJob, TextFormat};
use egui::{
    Color32, CornerRadius, CursorIcon, FontId, Frame, Margin, Pos2, ScrollArea, Sense, Stroke,
    StrokeKind, Vec2,
};

// Preview-matched tokens that don't yet have a 1:1 alias in `theme::*`.
pub(super) const DIVIDER: Color32 = theme::BORDER_HAIRLINE;
pub(super) const WELL_BORDER: Color32 = theme::BORDER_HAIRLINE;
pub(super) const COMPOSER_BORDER: Color32 = Color32::from_rgba_premultiplied(26, 26, 26, 26);
pub(super) const COMPOSER_BORDER_FOCUS: Color32 = Color32::from_rgba_premultiplied(76, 76, 76, 76);

pub(super) const SEG_TRACK_BG: Color32 = theme::BG_SEGMENT_TRACK;
pub(super) const SEG_TRACK_BORDER: Color32 = Color32::from_rgba_premultiplied(13, 13, 13, 13);
pub(super) const SEG_ACTIVE_BG: Color32 = theme::BG_PILL_ACTIVE;

pub(super) const USER_BUBBLE_BG: Color32 = theme::BG_PILL_ACTIVE;

pub(super) const BTN_HOVER_GHOST: Color32 = theme::BG_OVERLAY_BTN_HOVER;
pub(super) const BTN_ON_GHOST: Color32 = theme::BG_OVERLAY_BTN_ON;
pub(super) const BTN_SECONDARY_BG: Color32 = theme::BORDER_HAIRLINE;
pub(super) const BTN_SECONDARY_HOVER: Color32 = Color32::from_rgba_premultiplied(26, 26, 26, 26);
pub(super) const BTN_SECONDARY_BORDER: Color32 = theme::BORDER_SUBTLE;

pub(super) const LANG_BG: Color32 = Color32::from_rgba_premultiplied(13, 13, 13, 13);
pub(super) const LANG_HOVER: Color32 = Color32::from_rgba_premultiplied(23, 23, 23, 23);

pub(super) const CHIP_BG: Color32 = theme::BORDER_HAIRLINE;
pub(super) const CHIP_HOVER: Color32 = theme::BG_OVERLAY_BTN_ON;

pub(super) const INLINE_CODE_BG: Color32 = theme::BG_OVERLAY_BTN_HOVER;
pub(super) const INLINE_CODE_FG: Color32 = Color32::from_rgb(244, 244, 245);

pub(super) const META_TEXT: Color32 = theme::TEXT_MUTED;
pub(super) const GUTTER_TEXT: Color32 = theme::TEXT_DISABLED;
pub(super) const BODY_TEXT: Color32 = theme::TEXT_SECONDARY;
pub(super) const TRANSLATION_TEXT: Color32 = Color32::from_rgb(250, 250, 250);
pub(super) const RAW_TEXT: Color32 = Color32::from_rgb(212, 212, 216);

pub(super) const MENU_BG: Color32 = theme::BG_WINDOW;
pub(super) const MENU_BORDER: Color32 = theme::BORDER_SUBTLE;

pub(super) const PRIMARY_BTN_BG: Color32 = theme::CTA_FILL;
pub(super) const PRIMARY_BTN_HOVER: Color32 = theme::CTA_FILL_HOVER;
pub(super) const PRIMARY_BTN_INK: Color32 = theme::CTA_INK;

pub(super) const RADIUS_PANEL_BTN: u8 = 8;
pub(super) const RADIUS_ICON_BTN: u8 = 7;
pub(super) const RADIUS_COMPOSER: u8 = 10;

pub(super) fn draw_divider(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, color);
}

pub(super) fn paint_join_lines_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    p.line_segment(
        [
            Pos2::new(c.x - 5.2, c.y - 3.6),
            Pos2::new(c.x + 5.2, c.y - 3.6),
        ],
        s,
    );
    p.line_segment([Pos2::new(c.x - 5.2, c.y), Pos2::new(c.x + 1.4, c.y)], s);
    p.line_segment(
        [
            Pos2::new(c.x - 5.2, c.y + 3.6),
            Pos2::new(c.x + 5.2, c.y + 3.6),
        ],
        s,
    );
}

pub(super) fn paint_chevron_down(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.4, fg);
    p.line_segment(
        [Pos2::new(c.x - 3.2, c.y - 1.4), Pos2::new(c.x, c.y + 1.8)],
        s,
    );
    p.line_segment(
        [Pos2::new(c.x, c.y + 1.8), Pos2::new(c.x + 3.2, c.y - 1.4)],
        s,
    );
}

pub(super) fn paint_check_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    p.line_segment(
        [
            Pos2::new(c.x - 3.6, c.y + 0.2),
            Pos2::new(c.x - 1.0, c.y + 2.8),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 1.0, c.y + 2.8),
            Pos2::new(c.x + 4.0, c.y - 2.6),
        ],
        s,
    );
}

pub(super) fn paint_send_up_arrow(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.65, fg);
    p.line_segment([Pos2::new(c.x, c.y + 4.6), Pos2::new(c.x, c.y - 4.4)], s);
    p.line_segment(
        [Pos2::new(c.x - 4.0, c.y - 0.6), Pos2::new(c.x, c.y - 4.6)],
        s,
    );
    p.line_segment(
        [Pos2::new(c.x + 4.0, c.y - 0.6), Pos2::new(c.x, c.y - 4.6)],
        s,
    );
}

pub(super) fn paint_swap(p: &egui::Painter, c: Pos2, fg: Color32) {
    for dir in [-1., 1.] {
        let point = |x, y| c + Vec2::new(x, y) * dir;
        p.add(egui::Shape::line(
            vec![point(-6., -2.5), point(6., -2.5), point(3., -5.5)],
            Stroke::new(1.3, fg),
        ));
    }
}

pub(super) fn paint_right_arrow(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.4, fg);
    p.line_segment([Pos2::new(c.x - 4.5, c.y), Pos2::new(c.x + 4.5, c.y)], s);
    p.line_segment(
        [Pos2::new(c.x + 1.2, c.y - 3.2), Pos2::new(c.x + 4.5, c.y)],
        s,
    );
    p.line_segment(
        [Pos2::new(c.x + 1.2, c.y + 3.2), Pos2::new(c.x + 4.5, c.y)],
        s,
    );
}

pub(super) fn paint_spinner(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let center = rect.center();
    let radius = (size * 0.5 - 1.5).max(3.0);
    let p = ui.painter();
    p.circle_stroke(center, radius, Stroke::new(1.5, DIVIDER));
    let time = ui.ctx().input(|i| i.time) as f32;
    let start = time * 5.2;
    let sweep = std::f32::consts::PI * 0.65;
    let steps = 12;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let a = start + sweep * (i as f32 / steps as f32);
        pts.push(Pos2::new(
            center.x + radius * a.cos(),
            center.y + radius * a.sin(),
        ));
    }
    p.add(egui::Shape::line(pts, Stroke::new(1.6, BODY_TEXT)));
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(16));
}

pub(super) fn paint_status_badge(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    p.circle_filled(c, 12.5, theme::WARN_ICON_BG);
    p.circle_stroke(
        c,
        12.5,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(224, 154, 18, 72)),
    );
    p.line_segment(
        [Pos2::new(c.x, c.y - 4.6), Pos2::new(c.x, c.y + 1.0)],
        Stroke::new(1.8, theme::WARN_TEXT),
    );
    p.circle_filled(Pos2::new(c.x, c.y + 4.6), 1.2, theme::WARN_TEXT);
}

pub(super) fn header_icon_btn(
    ui: &mut egui::Ui,
    active: bool,
    paint_icon: fn(&egui::Painter, Pos2, Color32),
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    let hovered = response.hovered();
    let bg = if active {
        BTN_ON_GHOST
    } else if hovered {
        BTN_HOVER_GHOST
    } else {
        Color32::TRANSPARENT
    };
    let fg = if active || hovered {
        Color32::WHITE
    } else {
        theme::TEXT_TERTIARY
    };
    let p = ui.painter();
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(RADIUS_ICON_BTN), bg);
    }
    paint_icon(p, rect.center(), fg);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

pub(super) fn action_btn(
    ui: &mut egui::Ui,
    label: &str,
    primary: bool,
    enabled: bool,
    paint_icon: Option<fn(&egui::Painter, Pos2, Color32)>,
) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(13.0),
        Color32::PLACEHOLDER,
    );
    let icon_space = if paint_icon.is_some() { 22.0 } else { 0.0 };
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(24.0 + icon_space + galley.size().x, 30.0), sense);
    let hovered = enabled && response.hovered();
    let down = enabled && response.is_pointer_button_down_on();

    let (fill, stroke, ink) = if !enabled {
        (
            BTN_SECONDARY_BG,
            Stroke::new(1.0, WELL_BORDER),
            theme::TEXT_MUTED,
        )
    } else if primary {
        let bg = if down {
            theme::CTA_FILL_ACTIVE
        } else if hovered {
            PRIMARY_BTN_HOVER
        } else {
            PRIMARY_BTN_BG
        };
        (bg, Stroke::NONE, PRIMARY_BTN_INK)
    } else {
        let bg = if down {
            BTN_ON_GHOST
        } else if hovered {
            BTN_SECONDARY_HOVER
        } else {
            BTN_SECONDARY_BG
        };
        (
            bg,
            Stroke::new(1.0, BTN_SECONDARY_BORDER),
            if hovered { Color32::WHITE } else { BODY_TEXT },
        )
    };

    let p = ui.painter();
    let radius = CornerRadius::same(RADIUS_PANEL_BTN);
    p.rect_filled(rect, radius, fill);
    if stroke != Stroke::NONE {
        p.rect_stroke(rect, radius, stroke, StrokeKind::Inside);
    }
    let mut x = rect.left() + 12.0;
    if let Some(icon_fn) = paint_icon {
        icon_fn(p, Pos2::new(x + 8.0, rect.center().y), ink);
        x += icon_space;
    }
    p.galley(
        Pos2::new(x, rect.center().y - galley.size().y * 0.5),
        galley,
        ink,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

pub(super) fn compact_ghost_btn(
    ui: &mut egui::Ui,
    label: &str,
    paint_icon: Option<fn(&egui::Painter, Pos2, Color32)>,
) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(12.0),
        Color32::PLACEHOLDER,
    );
    let icon_space = if paint_icon.is_some() { 18.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(18.0 + icon_space + galley.size().x, 26.0),
        Sense::click(),
    );
    let hovered = resp.hovered();
    let p = ui.painter();
    p.rect_filled(
        rect,
        CornerRadius::same(RADIUS_ICON_BTN),
        if hovered { LANG_HOVER } else { LANG_BG },
    );
    let ink = if hovered { Color32::WHITE } else { RAW_TEXT };
    let mut x = rect.left() + 9.0;
    if let Some(icon_fn) = paint_icon {
        icon_fn(p, Pos2::new(x + 6.0, rect.center().y), ink);
        x += 18.0;
    }
    p.galley(
        Pos2::new(x, rect.center().y - galley.size().y * 0.5),
        galley,
        ink,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

pub(super) fn prompt_chip_btn(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(12.0),
        Color32::PLACEHOLDER,
    );
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 20.0, 27.0), Sense::click());
    let hovered = resp.hovered();
    let fill = if active {
        BTN_ON_GHOST
    } else if hovered {
        CHIP_HOVER
    } else {
        CHIP_BG
    };
    let ink = if active || hovered {
        Color32::WHITE
    } else {
        RAW_TEXT
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(RADIUS_PANEL_BTN), fill);
    if active {
        p.rect_stroke(
            rect,
            CornerRadius::same(RADIUS_PANEL_BTN),
            Stroke::new(1.0, BTN_SECONDARY_BORDER),
            StrokeKind::Inside,
        );
    }
    p.galley(
        Pos2::new(rect.left() + 10.0, rect.center().y - galley.size().y * 0.5),
        galley,
        ink,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

pub(super) fn send_icon_btn(ui: &mut egui::Ui, enabled: bool, tooltip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    let hovered = enabled && resp.hovered();
    let fill = if !enabled {
        BTN_SECONDARY_BG
    } else if hovered {
        PRIMARY_BTN_HOVER
    } else {
        PRIMARY_BTN_BG
    };
    let icon_col = if enabled {
        PRIMARY_BTN_INK
    } else {
        theme::TEXT_MUTED
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(RADIUS_ICON_BTN), fill);
    paint_send_up_arrow(p, rect.center(), icon_col);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip)
}

pub(super) fn copied_status_pill(ui: &mut egui::Ui) {
    let galley = ui.painter().layout_no_wrap(
        "Copied".to_string(),
        FontId::proportional(13.0),
        theme::OK_EMERALD,
    );
    let (rect, _) = ui.allocate_exact_size(Vec2::new(galley.size().x + 36.0, 30.0), Sense::hover());
    let p = ui.painter();
    let r = CornerRadius::same(RADIUS_PANEL_BTN);
    p.rect_filled(rect, r, theme::OK_EMERALD_BG);
    p.rect_stroke(
        rect,
        r,
        Stroke::new(1.0, theme::OK_EMERALD_BORDER),
        StrokeKind::Inside,
    );
    paint_check_icon(
        p,
        Pos2::new(rect.left() + 14.0, rect.center().y),
        theme::OK_EMERALD,
    );
    p.galley(
        Pos2::new(rect.left() + 24.0, rect.center().y - galley.size().y * 0.5),
        galley,
        theme::OK_EMERALD,
    );
}

pub(super) fn segment_tab(ui: &mut egui::Ui, label: &str, active: bool) -> bool {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(12.0),
        Color32::PLACEHOLDER,
    );
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 18.0, 24.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if active {
        p.rect_filled(rect, CornerRadius::same(6), SEG_ACTIVE_BG);
        p.rect_stroke(
            rect,
            CornerRadius::same(6),
            Stroke::new(1.0, SEG_TRACK_BORDER),
            StrokeKind::Inside,
        );
    }
    let ink = if active {
        Color32::WHITE
    } else if hovered {
        theme::TEXT_PRIMARY
    } else {
        theme::TEXT_TERTIARY
    };
    p.galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        ink,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

pub(super) fn segment_control(
    ui: &mut egui::Ui,
    first_label: &str,
    second_label: &str,
    first_active: bool,
) -> Option<bool> {
    let mut picked = None;
    Frame::new()
        .fill(SEG_TRACK_BG)
        .stroke(Stroke::new(1.0, SEG_TRACK_BORDER))
        .corner_radius(CornerRadius::same(RADIUS_PANEL_BTN))
        .inner_margin(Margin::same(1))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 24.;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                // The OCR toolbar places controls from the right edge inward.
                if segment_tab(ui, second_label, !first_active) && first_active {
                    picked = Some(false);
                }
                if segment_tab(ui, first_label, first_active) && !first_active {
                    picked = Some(true);
                }
            });
        });
    picked
}

pub(super) fn static_lang_chip(ui: &mut egui::Ui, label: &str, dot: Option<Color32>) {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), FontId::proportional(13.0), BODY_TEXT);
    let dot_w = if dot.is_some() { 14.0 } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(20.0 + dot_w + galley.size().x, 26.0),
        Sense::hover(),
    );
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(RADIUS_ICON_BTN), LANG_BG);
    let mut x = rect.left() + 10.0;
    if let Some(col) = dot {
        p.circle_filled(Pos2::new(x + 3.5, rect.center().y), 3.5, col);
        x += 14.0;
    }
    p.galley(
        Pos2::new(x, rect.center().y - galley.size().y * 0.5),
        galley,
        BODY_TEXT,
    );
}

pub(super) fn lang_chip_dropdown(
    ui: &mut egui::Ui,
    id_salt: &str,
    prefix: Option<&str>,
    current_code: &str,
    languages: &[(&'static str, &'static str)],
    display_name: &str,
) -> Option<&'static str> {
    let mut chosen = None;
    let mut job = LayoutJob::default();
    if let Some(pre) = prefix {
        job.append(
            pre,
            0.0,
            TextFormat {
                font_id: FontId::proportional(12.5),
                color: theme::TEXT_TERTIARY,
                ..Default::default()
            },
        );
    }
    job.append(
        display_name,
        0.0,
        TextFormat {
            font_id: FontId::proportional(13.0),
            color: BODY_TEXT,
            ..Default::default()
        },
    );
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let width = 10.0 + galley.size().x + 6.0 + 14.0 + 8.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    p.rect_filled(
        rect,
        CornerRadius::same(RADIUS_ICON_BTN),
        if hovered { LANG_HOVER } else { LANG_BG },
    );
    p.galley(
        Pos2::new(rect.left() + 10.0, rect.center().y - galley.size().y * 0.5),
        galley,
        BODY_TEXT,
    );
    paint_chevron_down(
        p,
        Pos2::new(rect.right() - 14.0, rect.center().y),
        if hovered {
            Color32::WHITE
        } else {
            theme::TEXT_MUTED
        },
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    egui::Popup::menu(&resp)
        .id(ui.make_persistent_id(id_salt))
        .frame(
            Frame::new()
                .fill(MENU_BG)
                .stroke(Stroke::new(1.0, MENU_BORDER))
                .corner_radius(CornerRadius::same(RADIUS_COMPOSER))
                .inner_margin(Margin::same(5)),
        )
        .show(|ui| {
            let height = (ui.ctx().content_rect().height() - 20.).clamp(28., 228.);
            ScrollArea::vertical().max_height(height).show(ui, |ui| {
                ui.set_min_width(172.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                for &(code, name) in languages {
                    let selected = current_code.eq_ignore_ascii_case(code);
                    let row_w = ui.available_width().max(160.0);
                    let (row_rect, row_resp) =
                        ui.allocate_exact_size(Vec2::new(row_w, 28.0), Sense::click());
                    let row_hover = row_resp.hovered();
                    if row_hover || selected {
                        ui.painter().rect_filled(
                            row_rect,
                            CornerRadius::same(RADIUS_ICON_BTN),
                            if row_hover { BTN_HOVER_GHOST } else { LANG_BG },
                        );
                    }
                    let text_col = if row_hover || selected {
                        Color32::WHITE
                    } else {
                        RAW_TEXT
                    };
                    let row_galley = ui.painter().layout_no_wrap(
                        name.to_string(),
                        FontId::proportional(13.0),
                        text_col,
                    );
                    ui.painter().galley(
                        Pos2::new(
                            row_rect.left() + 9.0,
                            row_rect.center().y - row_galley.size().y * 0.5,
                        ),
                        row_galley,
                        text_col,
                    );
                    if selected {
                        paint_check_icon(
                            ui.painter(),
                            Pos2::new(row_rect.right() - 14.0, row_rect.center().y),
                            Color32::WHITE,
                        );
                    }
                    if row_hover {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if row_resp.clicked() {
                        chosen = Some(code);
                    }
                }
            });
        });

    chosen
}

pub(super) fn warning_banner(ui: &mut egui::Ui, text: &str) {
    Frame::new()
        .fill(theme::WARN_BANNER_BG)
        .stroke(Stroke::new(1.0, theme::WARN_BANNER_BORDER))
        .corner_radius(CornerRadius::same(RADIUS_PANEL_BTN))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .size(12.0)
                        .color(theme::WARN_BANNER_TEXT),
                )
                .wrap(),
            );
        });
}

pub(super) fn meta_label(ui: &mut egui::Ui, text: &str, max_width: f32) {
    let mut job = LayoutJob::single_section(
        text.to_string(),
        TextFormat {
            font_id: FontId::proportional(12.0),
            color: META_TEXT,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_width.max(40.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    ui.add(egui::Label::new(job).truncate());
}
