mod markdown;
mod quick_ask;
#[cfg(test)]
mod tests;
mod toast;

use crate::providers::SnipOutput;
use crate::providers::{AskAttachment, AskRole, SnipAction};
use crate::snip::toolbar::{
    paint_area_icon, paint_close_icon, paint_copy_icon, paint_download_icon,
    paint_highlight_tool_icon, paint_pin_icon,
};
use crate::ui::ocr_highlight;
use crate::ui::popup::{
    COPY_FEEDBACK_DURATION, POPUP_HEIGHT_MAX_RESULT, PopupContent, QUICK_ASK_HEIGHT_MAX,
    QuickAskPreview, QuickAskState, SnipPopupApp, ToastKind,
};
use crate::ui::theme;
use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Panel, Popup, Pos2,
    Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Vec2, ViewportCommand,
};
use markdown::{detect_code_language, render_v2_markdown};
use quick_ask::render_quick_ask_body;
use toast::render_v2_toast;

const HEADER_HEIGHT: f32 = 52.0;
const FOOTER_HEIGHT: f32 = 56.0;

const QUICK_LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("vi", "Vietnamese"),
    ("zh-CN", "Chinese (Simplified)"),
    ("zh-TW", "Chinese (Traditional)"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("pt", "Portuguese"),
    ("ru", "Russian"),
    ("ar", "Arabic"),
    ("hi", "Hindi"),
    ("id", "Indonesian"),
    ("th", "Thai"),
    ("it", "Italian"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("cs", "Czech"),
    ("sv", "Swedish"),
    ("da", "Danish"),
    ("fi", "Finnish"),
    ("no", "Norwegian"),
    ("el", "Greek"),
    ("he", "Hebrew"),
    ("hu", "Hungarian"),
    ("ro", "Romanian"),
    ("ms", "Malay"),
    ("tl", "Filipino"),
    ("bn", "Bengali"),
];

fn language_display_name(code: &str) -> String {
    let trimmed = code.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return "Auto".to_string();
    }
    for &(c, name) in QUICK_LANGUAGES {
        if c.eq_ignore_ascii_case(trimmed) {
            return name.to_string();
        }
    }
    if trimmed.eq_ignore_ascii_case("zh") {
        return "Chinese".to_string();
    }
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => "Auto".to_string(),
    }
}

fn short_provider_display(raw: &str) -> String {
    let base = raw.split(" (").next().unwrap_or(raw).trim();
    if let Some((_, right)) = base.rsplit_once(" · ") {
        let r = right.trim();
        if !r.is_empty() {
            return r.to_string();
        }
    }
    base.to_string()
}

pub fn render_popup(app: &mut SnipPopupApp, ui: &mut egui::Ui, ctx: &egui::Context) {
    if matches!(app.content, PopupContent::Toast { .. }) {
        let hovered = ctx.input(|i| i.pointer.has_pointer());
        render_v2_toast(app, ui, ctx, hovered);
        return;
    }

    Panel::top("snip_header")
        .exact_size(HEADER_HEIGHT)
        .show_separator_line(false)
        .frame(Frame::NONE.fill(theme::BG_HEADER))
        .show(ui, |ui| {
            render_header(app, ui, ctx);
        });

    let show_footer = matches!(
        app.content,
        PopupContent::Result { .. } | PopupContent::Ocr { .. }
    );
    if show_footer {
        Panel::bottom("snip_footer")
            .exact_size(FOOTER_HEIGHT)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(theme::BG_FOOTER))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                draw_hairline(ui);
                render_footer(app, ui, ctx);
            });
    }

    let mut measured_body_h: Option<f32> = None;
    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(theme::BG_WINDOW))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let is_streaming_bar = matches!(
                app.content,
                PopupContent::Loading { .. }
                    | PopupContent::Result {
                        is_streaming: true,
                        ..
                    }
                    | PopupContent::Ocr {
                        ai_enhancing: true,
                        ..
                    }
                    | PopupContent::QuickAsk(QuickAskState {
                        is_streaming: true,
                        ..
                    })
            );
            if is_streaming_bar {
                render_loading_shimmer(ui);
            }
            measured_body_h = render_body(app, ui, ctx);
        });

    if let Some(inner_h) = measured_body_h {
        let chrome_h = HEADER_HEIGHT + 16.0 + if show_footer { FOOTER_HEIGHT } else { 0.0 } + 4.0;
        app.sync_measured_height(ctx, chrome_h + inner_h);
    }
}

fn draw_hairline(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::BORDER_HAIRLINE);
}

fn render_loading_shimmer(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.5), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::BORDER_HAIRLINE);
    let t = (ui.ctx().input(|i| i.time) * 1.25).fract() as f32;
    let bar_w = rect.width() * 0.26;
    let start_x = rect.left() - bar_w + (rect.width() + bar_w) * t;
    let bar = Rect::from_min_max(
        Pos2::new(start_x.max(rect.left()), rect.top()),
        Pos2::new((start_x + bar_w).min(rect.right()), rect.bottom()),
    );
    if bar.width() > 0.0 {
        ui.painter().rect_filled(bar, 1.0, theme::SHIMMER_BAR);
    }
}

fn paint_reticle_mark(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
    let tex = crate::ui::brand::header_mark_texture(ui.ctx());
    ui.painter().image(
        tex.id(),
        rect,
        egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn header_icon_btn(
    ui: &mut egui::Ui,
    active: bool,
    paint_icon: fn(&egui::Painter, Pos2, Color32),
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    let hovered = response.hovered();
    let bg = if active {
        theme::ACCENT_TINT
    } else if hovered {
        theme::BG_OVERLAY_BTN_ON
    } else {
        Color32::TRANSPARENT
    };
    let fg = if active {
        theme::ACCENT_PICK
    } else if hovered {
        theme::TEXT_PRIMARY
    } else {
        theme::TEXT_MUTED
    };
    let p = ui.painter();
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), bg);
    }
    paint_icon(p, rect.center(), fg);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

fn paint_join_lines_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    p.line_segment(
        [
            Pos2::new(c.x - 5.5, c.y - 3.8),
            Pos2::new(c.x + 5.5, c.y - 3.8),
        ],
        s,
    );
    p.line_segment([Pos2::new(c.x - 5.5, c.y), Pos2::new(c.x + 1.5, c.y)], s);
    p.line_segment(
        [
            Pos2::new(c.x - 5.5, c.y + 3.8),
            Pos2::new(c.x + 5.5, c.y + 3.8),
        ],
        s,
    );
}

fn paint_shield_check_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.4, fg);
    let pts = [
        Pos2::new(c.x, c.y - 5.8),
        Pos2::new(c.x + 4.8, c.y - 3.8),
        Pos2::new(c.x + 4.8, c.y + 0.2),
        Pos2::new(c.x, c.y + 5.8),
        Pos2::new(c.x - 4.8, c.y + 0.2),
        Pos2::new(c.x - 4.8, c.y - 3.8),
    ];
    for i in 0..pts.len() {
        p.line_segment([pts[i], pts[(i + 1) % pts.len()]], s);
    }
    p.line_segment(
        [
            Pos2::new(c.x - 2.0, c.y + 0.2),
            Pos2::new(c.x - 0.5, c.y + 1.8),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 0.5, c.y + 1.8),
            Pos2::new(c.x + 2.4, c.y - 1.6),
        ],
        s,
    );
}

fn paint_chevron_down(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.4, fg);
    p.line_segment(
        [Pos2::new(c.x - 3.2, c.y - 1.4), Pos2::new(c.x, c.y + 2.0)],
        s,
    );
    p.line_segment(
        [Pos2::new(c.x, c.y + 2.0), Pos2::new(c.x + 3.2, c.y - 1.4)],
        s,
    );
}

fn paint_send_arrow(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    p.line_segment([Pos2::new(c.x - 5.0, c.y), Pos2::new(c.x + 5.0, c.y)], s);
    p.line_segment(
        [Pos2::new(c.x + 0.8, c.y - 4.2), Pos2::new(c.x + 5.0, c.y)],
        s,
    );
    p.line_segment(
        [Pos2::new(c.x + 0.8, c.y + 4.2), Pos2::new(c.x + 5.0, c.y)],
        s,
    );
}

fn popover_action_btn(
    ui: &mut egui::Ui,
    label: &str,
    primary: bool,
    paint_icon: Option<fn(&egui::Painter, Pos2, Color32)>,
) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(13.0),
        Color32::PLACEHOLDER,
    );
    let icon_space = if paint_icon.is_some() { 24.0 } else { 0.0 };
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(24.0 + icon_space + galley.size().x, 32.0),
        Sense::click(),
    );
    let hovered = response.hovered();
    let down = response.is_pointer_button_down_on();

    let (fill, ink) = if primary {
        let bg = if down {
            theme::CTA_FILL_ACTIVE
        } else if hovered {
            theme::CTA_FILL_HOVER
        } else {
            theme::CTA_FILL
        };
        (bg, theme::CTA_INK)
    } else {
        let bg = if down {
            theme::BG_PILL_ACTIVE
        } else if hovered {
            theme::BG_PILL_HOVER
        } else {
            theme::BG_PILL
        };
        (
            bg,
            if hovered {
                Color32::WHITE
            } else {
                theme::TEXT_SECONDARY
            },
        )
    };

    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), fill);
    let mut x = rect.left() + 12.0;
    if let Some(icon_fn) = paint_icon {
        icon_fn(p, Pos2::new(x + 8.0, rect.center().y), ink);
        x += 24.0;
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

fn copied_status_pill(ui: &mut egui::Ui) {
    let font = FontId::proportional(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap("Copied".to_string(), font, theme::OK_EMERALD);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(galley.size().x + 36.0, 32.0), Sense::hover());
    let p = ui.painter();
    let r = CornerRadius::same(theme::RADIUS_MD);
    p.rect_filled(rect, r, theme::OK_EMERALD_BG);
    p.rect_stroke(
        rect,
        r,
        Stroke::new(1.0, theme::OK_EMERALD_BORDER),
        StrokeKind::Inside,
    );
    let c = Pos2::new(rect.left() + 14.0, rect.center().y);
    let s = Stroke::new(1.6, theme::OK_EMERALD);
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
            Pos2::new(c.x + 4.0, c.y - 2.8),
        ],
        s,
    );
    p.galley(
        Pos2::new(rect.left() + 24.0, rect.center().y - galley.size().y * 0.5),
        galley,
        theme::OK_EMERALD,
    );
}

fn language_chip_dropdown(
    ui: &mut egui::Ui,
    id_salt: &str,
    prefix: Option<&str>,
    current_code: &str,
) -> Option<String> {
    let display = language_display_name(current_code);
    let mut chosen = None;

    let mut job = LayoutJob::default();
    if let Some(pre) = prefix {
        job.append(
            pre,
            0.0,
            TextFormat {
                font_id: FontId::proportional(12.0),
                color: theme::TEXT_TERTIARY,
                ..Default::default()
            },
        );
    }
    job.append(
        &display,
        0.0,
        TextFormat {
            font_id: FontId::proportional(12.0),
            color: Color32::WHITE,
            ..Default::default()
        },
    );
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let width = 10.0 + galley.size().x + 6.0 + 12.0 + 10.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    p.rect_filled(
        rect,
        CornerRadius::same(theme::RADIUS_MD),
        if hovered {
            theme::BG_PILL_HOVER
        } else {
            theme::BG_PILL
        },
    );
    p.galley(
        Pos2::new(rect.left() + 10.0, rect.center().y - galley.size().y * 0.5),
        galley,
        Color32::WHITE,
    );
    paint_chevron_down(
        p,
        Pos2::new(rect.right() - 15.0, rect.center().y),
        if hovered {
            Color32::WHITE
        } else {
            theme::TEXT_TERTIARY
        },
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    Popup::menu(&resp)
        .id(ui.make_persistent_id(id_salt))
        .show(|ui| {
            ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                ui.set_min_width(176.0);
                for &(code, name) in QUICK_LANGUAGES {
                    let selected = current_code.eq_ignore_ascii_case(code);
                    if ui.selectable_label(selected, name).clicked() {
                        chosen = Some(code.to_string());
                    }
                }
            });
        });

    chosen
}

fn static_chip(ui: &mut egui::Ui, label: &str, dot: Option<(Color32, bool)>) {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(12.0),
        theme::TEXT_TERTIARY,
    );
    let dot_w = if dot.is_some() { 8.0 + 6.0 } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(10.0 * 2.0 + dot_w + galley.size().x, 28.0),
        Sense::hover(),
    );
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), theme::BG_PILL);
    let mut x = rect.left() + 10.0;
    if let Some((col, is_square)) = dot {
        if is_square {
            let sq = Rect::from_center_size(Pos2::new(x + 4.0, rect.center().y), Vec2::splat(8.0));
            p.rect_filled(sq, CornerRadius::same(2), col);
        } else {
            p.circle_filled(Pos2::new(x + 3.0, rect.center().y), 3.0, col);
        }
        x += 14.0;
    }
    p.galley(
        Pos2::new(x, rect.center().y - galley.size().y * 0.5),
        galley,
        theme::TEXT_TERTIARY,
    );
}

fn paint_status_badge(ui: &mut egui::Ui, is_warning: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    if is_warning {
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
    } else {
        p.circle_filled(c, 12.5, theme::OK_EMERALD_BG);
        p.circle_stroke(c, 12.5, Stroke::new(1.0, theme::OK_EMERALD_BORDER));
        let s = Stroke::new(1.7, theme::OK_EMERALD);
        p.line_segment(
            [
                Pos2::new(c.x - 4.2, c.y + 0.4),
                Pos2::new(c.x - 1.0, c.y + 3.5),
            ],
            s,
        );
        p.line_segment(
            [
                Pos2::new(c.x - 1.0, c.y + 3.5),
                Pos2::new(c.x + 4.8, c.y - 3.2),
            ],
            s,
        );
    }
}

fn render_header(app: &mut SnipPopupApp, ui: &mut egui::Ui, ctx: &egui::Context) {
    let drag_rect = ui.max_rect();
    let drag_sense = ui.interact(drag_rect, ui.scope_id().with("header_drag"), Sense::drag());

    Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 10,
            top: 10,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                paint_reticle_mark(ui);
                ui.add_space(4.0);

                match &app.content {
                    PopupContent::Ocr { text, .. } => {
                        let lines = text.lines().count().max(1);
                        ui.label(
                            RichText::new("Text")
                                .size(14.0)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                        let suffix = if lines == 1 {
                            "1 line".to_string()
                        } else {
                            format!("{lines} lines")
                        };
                        ui.label(RichText::new(suffix).size(12.0).color(theme::TEXT_MUTED));
                    }
                    PopupContent::Result { .. } | PopupContent::Loading { .. } => {
                        let title = match app.active_action {
                            SnipAction::Translate => "Translate",
                            SnipAction::ExplainCode => "Explain",
                            SnipAction::Ocr => "Text",
                        };
                        ui.label(
                            RichText::new(title)
                                .size(14.0)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                    }
                    PopupContent::QuickAsk(state) => {
                        ui.label(
                            RichText::new("Quick Ask")
                                .size(14.0)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                        if let Some(ref provider) = state.provider_label {
                            ui.label(
                                RichText::new(short_provider_display(provider))
                                    .size(12.0)
                                    .color(theme::TEXT_MUTED),
                            );
                        }
                    }
                    _ => {
                        ui.label(
                            RichText::new("Reticle")
                                .size(14.0)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                    }
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    if header_icon_btn(ui, false, paint_close_icon)
                        .on_hover_text("Close (Esc)")
                        .clicked()
                    {
                        app.hide_popup(ctx);
                    }

                    if header_icon_btn(ui, app.pinned, paint_pin_icon)
                        .on_hover_text(if app.pinned {
                            "Unpin popup"
                        } else {
                            "Keep floating on top"
                        })
                        .clicked()
                    {
                        app.pinned = !app.pinned;
                    }
                });
            });
        });

    if drag_sense.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

fn render_body(app: &mut SnipPopupApp, ui: &mut egui::Ui, ctx: &egui::Context) -> Option<f32> {
    Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: 0,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;

            match &app.content {
                PopupContent::Ocr { .. } => Some(render_ocr(app, ui, ctx)),
                PopupContent::QuickAsk(_) => render_quick_ask_body(app, ui, ctx),
                PopupContent::Loading { action } => Some(render_loading(ui, *action)),
                PopupContent::Error { .. } => Some(render_error(app, ui, ctx)),
                PopupContent::Result { .. } => Some(render_result(app, ui, ctx)),
                PopupContent::Hidden | PopupContent::Toast { .. } => None,
            }
        })
        .inner
}

fn render_ocr(app: &mut SnipPopupApp, ui: &mut egui::Ui, ctx: &egui::Context) -> f32 {
    let PopupContent::Ocr {
        text,
        format_kind,
        format_badge,
        ai_enhancing,
        user_edited,
        is_formatted_view,
        ..
    } = &mut app.content
    else {
        unreachable!()
    };
    let mut formatted = None;
    let outer = ui.vertical(|ui| {
        formatted = ocr_view_selector(
            ui,
            *format_kind,
            *format_badge,
            *ai_enhancing,
            *is_formatted_view,
        );
        ui.add_space(12.0);
        if ocr_editor(ui, text, *format_kind) {
            *user_edited = true;
            *format_badge = None;
        }
    });
    match formatted {
        Some(true) => app.apply_smart_format_ocr(ctx),
        Some(false) => app.reset_ocr_text(ctx),
        None => {}
    }
    outer.response.rect.height()
}

fn ocr_view_selector(
    ui: &mut egui::Ui,
    active_kind: Option<crate::ocr_format::SmartFormatKind>,
    format_badge: Option<&str>,
    ai_enhancing: bool,
    formatted_active: bool,
) -> Option<bool> {
    let mut selected = None;
    let (badge_fill, _badge_stroke, badge_text_col, badge_dot) =
        ocr_highlight::format_badge_palette(active_kind);
    let status_label = if ai_enhancing {
        "AI OCR…".to_string()
    } else {
        match format_badge {
            Some(kind) => kind.to_ascii_uppercase(),
            None => active_kind
                .map(|k| k.label().to_ascii_uppercase())
                .unwrap_or_else(|| "TEXT".to_string()),
        }
    };
    ui.horizontal(|ui| {
        ui.set_height(28.0);
        let text_galley =
            ui.painter()
                .layout_no_wrap(status_label, FontId::proportional(12.0), badge_text_col);
        let det_w = 10.0 + 6.0 + 6.0 + text_galley.size().x + 10.0;
        let (det_rect, _) = ui.allocate_exact_size(Vec2::new(det_w, 28.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(det_rect, CornerRadius::same(theme::RADIUS_MD), badge_fill);
        p.circle_filled(
            Pos2::new(det_rect.left() + 13.0, det_rect.center().y),
            3.0,
            if ai_enhancing {
                theme::ACCENT_PICK
            } else {
                badge_dot
            },
        );
        p.galley(
            Pos2::new(
                det_rect.left() + 22.0,
                det_rect.center().y - text_galley.size().y * 0.5,
            ),
            text_galley,
            if ai_enhancing {
                theme::ACCENT_PICK
            } else {
                badge_text_col
            },
        );

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            Frame::new()
                .fill(theme::BG_SEGMENT_TRACK)
                .corner_radius(CornerRadius::same(theme::RADIUS_MD))
                .inner_margin(Margin::same(2))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if segment_tab(ui, "Formatted", formatted_active) && !formatted_active {
                            selected = Some(true);
                        }
                        if segment_tab(ui, "Raw", !formatted_active) && formatted_active {
                            selected = Some(false);
                        }
                    });
                });
        });
    });

    selected
}

fn ocr_editor(
    ui: &mut egui::Ui,
    text: &mut String,
    active_kind: Option<crate::ocr_format::SmartFormatKind>,
) -> bool {
    let mut changed = false;
    let editor_id = ui.scope_id().with("ocr_inline_editor");
    let is_focused = ui.memory(|m| m.has_focus(editor_id));
    let card_stroke = if is_focused {
        Stroke::new(1.0, theme::BORDER_SUBTLE)
    } else {
        Stroke::NONE
    };

    Frame::new()
        .fill(theme::BG_CARD)
        .stroke(card_stroke)
        .corner_radius(CornerRadius::same(theme::RADIUS_MD))
        .inner_margin(Margin {
            left: 0,
            right: 12,
            top: 12,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let max_scroll_h = (POPUP_HEIGHT_MAX_RESULT - 180.0).max(120.0);
            ScrollArea::vertical()
                .max_height(max_scroll_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let line_count = text.lines().count().max(1);
                    let card_inner_w = ui.available_width();
                    let edit_w = (card_inner_w - 36.0).max(80.0);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        line_numbers(ui, line_count);
                        let mut layouter =
                            |ui: &egui::Ui, string: &dyn egui::TextBuffer, wrap_width: f32| {
                                let job = ocr_highlight::build_ocr_layout_job(
                                    string.as_str(),
                                    wrap_width.min(edit_w),
                                    active_kind,
                                );
                                ui.fonts_mut(|f| f.layout_job(job))
                            };
                        let edit = egui::TextEdit::multiline(text)
                            .id(editor_id)
                            .frame(Frame::NONE)
                            .desired_width(edit_w)
                            .desired_rows(line_count.clamp(3, 14))
                            .layouter(&mut layouter);
                        changed = ui.add(edit).changed();
                    });
                });
        });

    changed
}

fn line_numbers(ui: &mut egui::Ui, line_count: usize) {
    let mut gutter = String::with_capacity(line_count * 4);
    for n in 1..=line_count {
        use std::fmt::Write;
        if n > 1 {
            gutter.push('\n');
        }
        let _ = write!(gutter, "{n}");
    }
    let gutter_job = LayoutJob::single_section(
        gutter,
        TextFormat {
            font_id: FontId::monospace(12.0),
            color: theme::TEXT_DISABLED,
            line_height: Some(20.0),
            ..Default::default()
        },
    );
    ui.add_space(12.0);
    ui.allocate_ui_with_layout(
        Vec2::new(16.0, 20.0 * line_count as f32),
        Layout::top_down(Align::LEFT),
        |ui| {
            ui.add(egui::Label::new(gutter_job).selectable(false));
        },
    );
}

fn render_loading(ui: &mut egui::Ui, action: SnipAction) -> f32 {
    let verb = match action {
        SnipAction::Translate => "Translating…",
        SnipAction::ExplainCode => "Explaining…",
        SnipAction::Ocr => "Reading text…",
    };
    let r = ui.horizontal(|ui| {
        ui.label(RichText::new(verb).size(14.0).color(theme::TEXT_TERTIARY));
    });

    r.response.rect.height()
}

fn needs_config(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("config.json") || lower.contains("api key")
}

fn render_error(app: &mut SnipPopupApp, ui: &mut egui::Ui, ctx: &egui::Context) -> f32 {
    let PopupContent::Error { title, message } = &app.content else {
        unreachable!()
    };
    let needs_config = needs_config(message);
    let has_last_region = app.last_crop.is_some();
    let mut open_config_clicked = false;
    let mut retry_action = None;
    let mut dismiss_clicked = false;
    let r = ui.vertical(|ui| {
        Frame::new()
            .fill(theme::BG_CARD)
            .corner_radius(CornerRadius::same(theme::RADIUS_MD))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    paint_status_badge(ui, true);
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(title)
                                .size(13.5)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(message)
                                    .size(12.5)
                                    .color(theme::TEXT_TERTIARY),
                            )
                            .wrap(),
                        );
                    });
                });
            });

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if needs_config {
                if popover_action_btn(ui, "Open config.json", true, None).clicked() {
                    open_config_clicked = true;
                }
                if has_last_region
                    && popover_action_btn(ui, "Translate instead", false, None).clicked()
                {
                    retry_action = Some(SnipAction::Translate);
                }
            } else if has_last_region && popover_action_btn(ui, "Retry", true, None).clicked() {
                retry_action = Some(app.active_action);
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if popover_action_btn(ui, "Dismiss", false, None).clicked() {
                    dismiss_clicked = true;
                }
            });
        });
    });
    if open_config_clicked {
        app.open_config();
    }
    if let Some(act) = retry_action {
        app.dispatch_processing(ctx, act, false);
    }
    if dismiss_clicked {
        app.hide_popup(ctx);
    }

    r.response.rect.height()
}

fn render_result(app: &mut SnipPopupApp, ui: &mut egui::Ui, ctx: &egui::Context) -> f32 {
    let PopupContent::Result { output, .. } = &app.content else {
        unreachable!()
    };
    let current_tl = app.config.normalized_target_language();
    let mut chosen_lang = None;
    let mut submit_followup = false;
    let is_explain = app.active_action == SnipAction::ExplainCode || output.is_markdown;
    let followup_input = &mut app.followup_input;
    let body_w = ui.available_width().max(120.0);
    let scroll_out = ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(body_w);
            let inner = ui.vertical(|ui| {
                ui.set_max_width(body_w);

                chosen_lang = result_languages(ui, output, is_explain, &current_tl);
                ui.add_space(12.0);
                render_output(ui, output, is_explain);
                if is_explain {
                    ui.add_space(16.0);
                    if render_followup_input(ui, followup_input) {
                        submit_followup = true;
                    }
                }
            });
            inner.response.rect.height()
        });
    if let Some(lang) = chosen_lang {
        app.change_target_language(ctx, &lang);
    }
    if submit_followup {
        app.submit_explain_followup(ctx);
    }

    scroll_out.inner
}

fn result_languages(
    ui: &mut egui::Ui,
    output: &SnipOutput,
    is_explain: bool,
    current_tl: &str,
) -> Option<String> {
    ui.horizontal(|ui| {
        ui.set_height(28.0);
        ui.spacing_mut().item_spacing.x = 8.0;
        if is_explain {
            if let Some((lang_name, lang_col)) = detect_code_language(&output.primary_text) {
                static_chip(ui, lang_name, Some((lang_col, true)));
            }
            language_chip_dropdown(ui, "explain_lang_chip", Some("Answer in "), current_tl)
        } else {
            let src_name =
                language_display_name(output.detected_language.as_deref().unwrap_or("auto"));
            static_chip(ui, &src_name, None);
            ui.label(RichText::new("→").size(13.0).color(theme::ACCENT_PICK));
            language_chip_dropdown(ui, "translate_lang_chip", None, current_tl)
        }
    })
    .inner
}

fn render_output(ui: &mut egui::Ui, output: &SnipOutput, is_explain: bool) {
    if let Some(ref warning) = output.warning {
        Frame::new()
            .fill(theme::WARN_BANNER_BG)
            .stroke(Stroke::new(1.0, theme::WARN_BANNER_BORDER))
            .corner_radius(CornerRadius::same(theme::RADIUS_MD))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.add(
                    egui::Label::new(
                        RichText::new(warning)
                            .size(12.0)
                            .color(theme::WARN_BANNER_TEXT),
                    )
                    .wrap(),
                );
            });
        ui.add_space(12.0);
    }

    if !output.primary_text.is_empty() {
        if is_explain {
            render_v2_markdown(ui, &output.primary_text);
        } else {
            wrapped_text(
                ui,
                &output.primary_text,
                ui.available_width(),
                15.0,
                Color32::WHITE,
                24.0,
            );
        }
    }

    if !is_explain
        && let Some(ref raw_ocr) = output.original_text
        && !raw_ocr.trim().is_empty()
    {
        ui.add_space(16.0);
        Frame::new()
            .fill(theme::BG_CARD)
            .corner_radius(CornerRadius::same(theme::RADIUS_MD))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                wrapped_text(
                    ui,
                    raw_ocr.trim(),
                    ui.available_width(),
                    13.0,
                    theme::TEXT_MUTED,
                    20.0,
                );
            });
    }
}

fn wrapped_text(
    ui: &mut egui::Ui,
    text: &str,
    width: f32,
    size: f32,
    color: Color32,
    line_height: f32,
) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    job.append(
        text,
        0.0,
        TextFormat {
            font_id: FontId::proportional(size),
            color,
            line_height: Some(line_height),
            ..Default::default()
        },
    );
    ui.add(egui::Label::new(job).wrap().selectable(true));
}

fn segment_tab(ui: &mut egui::Ui, label: &str, active: bool) -> bool {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(12.0),
        Color32::PLACEHOLDER,
    );
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 20.0, 24.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if active {
        p.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_SM),
            theme::BG_PILL_ACTIVE,
        );
    }
    let ink = if active {
        Color32::WHITE
    } else if hovered {
        theme::TEXT_SECONDARY
    } else {
        theme::TEXT_MUTED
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

fn render_followup_input(ui: &mut egui::Ui, text: &mut String) -> bool {
    let mut submitted = false;
    Frame::new()
        .fill(theme::BG_WINDOW)
        .stroke(Stroke::new(1.0, theme::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(theme::RADIUS_MD))
        .inner_margin(Margin {
            left: 12,
            right: 4,
            top: 4,
            bottom: 4,
        })
        .show(ui, |ui| {
            ui.set_height(32.0);
            ui.horizontal_centered(|ui| {
                let edit_w = (ui.available_width() - 36.0).max(80.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(text)
                        .frame(Frame::NONE)
                        .font(FontId::proportional(13.0))
                        .text_color(theme::TEXT_PRIMARY)
                        .hint_text(
                            RichText::new("Ask a follow-up…")
                                .size(13.0)
                                .color(theme::TEXT_MUTED),
                        )
                        .desired_width(edit_w),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submitted = true;
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (btn_rect, btn_resp) =
                        ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
                    let fill = if btn_resp.hovered() {
                        Color32::from_rgb(255, 96, 68)
                    } else {
                        theme::ACCENT_PICK
                    };
                    let p = ui.painter();
                    p.rect_filled(btn_rect, CornerRadius::same(theme::RADIUS_SM), fill);
                    paint_send_arrow(p, btn_rect.center(), Color32::WHITE);
                    if btn_resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if btn_resp.on_hover_text("Send follow-up").clicked() {
                        submitted = true;
                    }
                });
            });
        });
    submitted
}

fn render_footer(app: &mut SnipPopupApp, ui: &mut egui::Ui, ctx: &egui::Context) {
    let is_ocr_view = matches!(app.content, PopupContent::Ocr { .. });
    let ocr_ai_enhancing = matches!(
        app.content,
        PopupContent::Ocr {
            ai_enhancing: true,
            ..
        }
    );
    let (is_streaming, provider_tag) = match &app.content {
        PopupContent::Result {
            output,
            is_streaming,
        } => (
            *is_streaming,
            Some(short_provider_display(&output.provider_label)),
        ),
        _ => (false, None),
    };
    let mut join_ocr = false;

    Frame::new()
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let just_copied = app
                    .copied_at
                    .map(|t| t.elapsed() < COPY_FEEDBACK_DURATION)
                    .unwrap_or(false);

                if just_copied {
                    copied_status_pill(ui);
                } else if popover_action_btn(ui, "Copy", true, Some(paint_copy_icon))
                    .on_hover_text("Copy to clipboard (Ctrl+C)")
                    .clicked()
                {
                    app.copy_primary_result(ctx);
                }

                if is_ocr_view {
                    if popover_action_btn(ui, "Join lines", false, Some(paint_join_lines_icon))
                        .on_hover_text("Join all lines into one clean line")
                        .clicked()
                    {
                        join_ocr = true;
                    }
                } else if popover_action_btn(ui, "New snip", false, Some(paint_area_icon))
                    .on_hover_text("Capture a new region")
                    .clicked()
                {
                    app.trigger_snip_overlay(ctx);
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if is_streaming || ocr_ai_enhancing {
                        ui.label(
                            RichText::new("Streaming…")
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                        );
                        let (dot, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
                        ui.painter()
                            .circle_filled(dot.center(), 3.0, theme::ACCENT_PICK);
                    } else if is_ocr_view {
                        ui.label(
                            RichText::new("On-device")
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                        );
                        let (ic, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                        paint_shield_check_icon(ui.painter(), ic.center(), theme::OK_EMERALD);
                    } else if let Some(tag) = provider_tag {
                        ui.label(RichText::new(tag).size(12.0).color(theme::TEXT_MUTED));
                        let (dot, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
                        ui.painter()
                            .circle_filled(dot.center(), 3.0, theme::OK_EMERALD);
                    }
                });
            });
        });

    if join_ocr {
        app.apply_join_ocr(ctx);
    }
}
