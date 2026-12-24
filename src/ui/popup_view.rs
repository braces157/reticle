use crate::providers::{AskAttachment, AskRole, SnipAction};
use crate::snip::toolbar::{
    paint_area_icon, paint_close_icon, paint_copy_icon, paint_download_icon,
    paint_highlight_tool_icon, paint_pin_icon, paint_play_icon, paint_video_icon,
};
use crate::ui::ocr_highlight;
use crate::ui::popup::{
    PopupContent, QuickAskPreview, QuickAskState, SnipPopupApp, ToastKind, COPY_FEEDBACK_DURATION,
    POPUP_HEIGHT_MAX_RESULT, QUICK_ASK_HEIGHT_MAX,
};
use crate::ui::theme;
use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Panel, Popup, Pos2,
    Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Vec2, ViewportCommand,
};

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

fn detect_code_language(markdown: &str) -> Option<(&'static str, Color32)> {
    for line in markdown.lines() {
        let trimmed = line.trim();
        if let Some(fence) = trimmed.strip_prefix("```") {
            let lang = fence.trim().to_ascii_lowercase();
            let hit = match lang.as_str() {
                "rs" | "rust" => Some(("Rust", Color32::from_rgb(222, 165, 132))),
                "py" | "python" => Some(("Python", Color32::from_rgb(53, 114, 165))),
                "ts" | "tsx" | "typescript" => {
                    Some(("TypeScript", Color32::from_rgb(49, 120, 198)))
                }
                "js" | "jsx" | "javascript" => {
                    Some(("JavaScript", Color32::from_rgb(241, 224, 90)))
                }
                "go" | "golang" => Some(("Go", Color32::from_rgb(0, 173, 216))),
                "json" => Some(("JSON", Color32::from_rgb(56, 189, 248))),
                "sql" => Some(("SQL", Color32::from_rgb(227, 140, 0))),
                "sh" | "bash" | "zsh" | "ps1" | "powershell" => {
                    Some(("Shell", Color32::from_rgb(137, 224, 81)))
                }
                "c" | "cpp" | "c++" => Some(("C++", Color32::from_rgb(243, 75, 125))),
                "java" => Some(("Java", Color32::from_rgb(176, 114, 25))),
                "cs" | "csharp" => Some(("C#", Color32::from_rgb(23, 134, 0))),
                "html" | "xml" => Some(("HTML", Color32::from_rgb(227, 76, 38))),
                "css" | "scss" => Some(("CSS", Color32::from_rgb(86, 61, 124))),
                "yaml" | "yml" => Some(("YAML", Color32::from_rgb(203, 23, 30))),
                "toml" => Some(("TOML", Color32::from_rgb(156, 66, 33))),
                _ => None,
            };
            if hit.is_some() {
                return hit;
            }
        }
    }
    None
}

/// Renders the v2 obsidian popover on a strict 4px grid (`16px` horizontal inset everywhere),
/// or the compact headerless `360×64` Copy/Notice toast card.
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
        let chrome_h =
            HEADER_HEIGHT + 16.0 + if show_footer { FOOTER_HEIGHT } else { 0.0 } + 4.0;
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
    p.line_segment([Pos2::new(c.x - 5.5, c.y - 3.8), Pos2::new(c.x + 5.5, c.y - 3.8)], s);
    p.line_segment([Pos2::new(c.x - 5.5, c.y), Pos2::new(c.x + 1.5, c.y)], s);
    p.line_segment([Pos2::new(c.x - 5.5, c.y + 3.8), Pos2::new(c.x + 5.5, c.y + 3.8)], s);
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
    p.line_segment([Pos2::new(c.x - 2.0, c.y + 0.2), Pos2::new(c.x - 0.5, c.y + 1.8)], s);
    p.line_segment([Pos2::new(c.x - 0.5, c.y + 1.8), Pos2::new(c.x + 2.4, c.y - 1.6)], s);
}

fn paint_chevron_down(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.4, fg);
    p.line_segment([Pos2::new(c.x - 3.2, c.y - 1.4), Pos2::new(c.x, c.y + 2.0)], s);
    p.line_segment([Pos2::new(c.x, c.y + 2.0), Pos2::new(c.x + 3.2, c.y - 1.4)], s);
}

fn paint_send_arrow(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    p.line_segment([Pos2::new(c.x - 5.0, c.y), Pos2::new(c.x + 5.0, c.y)], s);
    p.line_segment([Pos2::new(c.x + 0.8, c.y - 4.2), Pos2::new(c.x + 5.0, c.y)], s);
    p.line_segment([Pos2::new(c.x + 0.8, c.y + 4.2), Pos2::new(c.x + 5.0, c.y)], s);
}

/// v2 popover button (`32px` tall, `8px` radius, `0 12px` pad, `16px` icon + `8px` gap).
fn popover_action_btn(
    ui: &mut egui::Ui,
    label: &str,
    primary: bool,
    paint_icon: Option<fn(&egui::Painter, Pos2, Color32)>,
) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(13.0), Color32::PLACEHOLDER);
    let icon_space = if paint_icon.is_some() { 24.0 } else { 0.0 };
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(24.0 + icon_space + galley.size().x, 32.0), Sense::click());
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
        (bg, if hovered { Color32::WHITE } else { theme::TEXT_SECONDARY })
    };

    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), fill);
    let mut x = rect.left() + 12.0;
    if let Some(icon_fn) = paint_icon {
        icon_fn(p, Pos2::new(x + 8.0, rect.center().y), ink);
        x += 24.0;
    }
    p.galley(Pos2::new(x, rect.center().y - galley.size().y * 0.5), galley, ink);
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
    p.line_segment([Pos2::new(c.x - 3.6, c.y + 0.2), Pos2::new(c.x - 1.0, c.y + 2.8)], s);
    p.line_segment([Pos2::new(c.x - 1.0, c.y + 2.8), Pos2::new(c.x + 4.0, c.y - 2.8)], s);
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
        p.line_segment([Pos2::new(c.x - 4.2, c.y + 0.4), Pos2::new(c.x - 1.0, c.y + 3.5)], s);
        p.line_segment([Pos2::new(c.x - 1.0, c.y + 3.5), Pos2::new(c.x + 4.8, c.y - 3.2)], s);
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
                        let suffix = if lines == 1 { "1 line".to_string() } else { format!("{lines} lines") };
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
    let mut measured: Option<f32> = None;
    let mut open_config_clicked = false;
    let mut fallback_translate = false;
    let mut retry_action: Option<SnipAction> = None;
    let mut dismiss_clicked = false;
    let mut chosen_lang: Option<String> = None;
    let mut switch_to_raw = false;
    let mut switch_to_formatted = false;
    let mut submit_followup = false;

    let has_last_region = app.last_crop.is_some();
    let active_action = app.active_action;
    let current_tl = app.config.normalized_target_language();

    Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: 0,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;

            if let PopupContent::Ocr {
                text,
                format_kind,
                format_badge,
                ai_enhancing,
                user_edited,
                is_formatted_view,
                ..
            } = &mut app.content
            {
                let active_kind = *format_kind;
                let (badge_fill, _badge_stroke, badge_text_col, badge_dot) =
                    ocr_highlight::format_badge_palette(active_kind);
                let status_label = if *ai_enhancing {
                    "AI OCR…".to_string()
                } else {
                    match *format_badge {
                        Some(kind) => kind.to_ascii_uppercase(),
                        None => active_kind
                            .map(|k| k.label().to_ascii_uppercase())
                            .unwrap_or_else(|| "TEXT".to_string()),
                    }
                };
                let formatted_active = *is_formatted_view;

                let outer = ui.vertical(|ui| {
                    // Chip row: [● JSON]  ...  [Raw | Formatted]
                    ui.horizontal(|ui| {
                        ui.set_height(28.0);
                        let text_galley = ui.painter().layout_no_wrap(
                            status_label,
                            FontId::proportional(12.0),
                            badge_text_col,
                        );
                        let det_w = 10.0 + 6.0 + 6.0 + text_galley.size().x + 10.0;
                        let (det_rect, _) =
                            ui.allocate_exact_size(Vec2::new(det_w, 28.0), Sense::hover());
                        let p = ui.painter();
                        p.rect_filled(det_rect, CornerRadius::same(theme::RADIUS_MD), badge_fill);
                        p.circle_filled(
                            Pos2::new(det_rect.left() + 13.0, det_rect.center().y),
                            3.0,
                            if *ai_enhancing {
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
                            if *ai_enhancing {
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
                                        if segment_tab(ui, "Formatted", formatted_active)
                                            && !formatted_active
                                        {
                                            switch_to_formatted = true;
                                        }
                                        if segment_tab(ui, "Raw", !formatted_active)
                                            && formatted_active
                                        {
                                            switch_to_raw = true;
                                        }
                                    });
                                });
                        });
                    });

                    ui.add_space(12.0);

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
                                        // 32px left line-number gutter matching `.ln .g`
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
                                                ui.add(
                                                    egui::Label::new(gutter_job).selectable(false),
                                                );
                                            },
                                        );

                                        let mut layouter = |ui: &egui::Ui,
                                                            string: &dyn egui::TextBuffer,
                                                            wrap_width: f32| {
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
                                        let resp = ui.add(edit);
                                        if resp.changed() {
                                            *user_edited = true;
                                            if format_badge.is_some() {
                                                *format_badge = None;
                                            }
                                        }
                                    });
                                });
                        });
                });
                measured = Some(outer.response.rect.height());
                return;
            }

            if matches!(app.content, PopupContent::QuickAsk(_)) {
                measured = render_quick_ask_body(app, ui, ctx);
                return;
            }

            match &app.content {
                PopupContent::Hidden
                | PopupContent::Ocr { .. }
                | PopupContent::QuickAsk(_)
                | PopupContent::Toast { .. } => {}
                PopupContent::Loading { action } => {
                    let verb = match action {
                        SnipAction::Translate => "Translating…",
                        SnipAction::ExplainCode => "Explaining…",
                        SnipAction::Ocr => "Reading text…",
                    };
                    let r = ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(verb)
                                .size(14.0)
                                .color(theme::TEXT_TERTIARY),
                        );
                    });
                    measured = Some(r.response.rect.height());
                }
                PopupContent::Error { title, message } => {
                    let needs_config = message.to_ascii_lowercase().contains("config.json")
                        || message.to_ascii_lowercase().contains("api key");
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
                                if popover_action_btn(ui, "Open config.json", true, None).clicked()
                                {
                                    open_config_clicked = true;
                                }
                                if has_last_region
                                    && popover_action_btn(ui, "Translate instead", false, None)
                                        .clicked()
                                {
                                    fallback_translate = true;
                                }
                            } else if has_last_region
                                && popover_action_btn(ui, "Retry", true, None).clicked()
                            {
                                retry_action = Some(active_action);
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if popover_action_btn(ui, "Dismiss", false, None).clicked() {
                                    dismiss_clicked = true;
                                }
                            });
                        });
                    });
                    measured = Some(r.response.rect.height());
                }
                PopupContent::Result { output, .. } => {
                    let is_explain = active_action == SnipAction::ExplainCode || output.is_markdown;
                    let followup_input = &mut app.followup_input;
                    let body_w = ui.available_width().max(120.0);
                    let scroll_out = ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_max_width(body_w);
                            let inner = ui.vertical(|ui| {
                                ui.set_max_width(body_w);
                                // Top chip row (28px tall, 12px margin-bottom)
                                ui.horizontal(|ui| {
                                    ui.set_height(28.0);
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    if is_explain {
                                        if let Some((lang_name, lang_col)) =
                                            detect_code_language(&output.primary_text)
                                        {
                                            static_chip(ui, lang_name, Some((lang_col, true)));
                                        }
                                        if let Some(lang) = language_chip_dropdown(
                                            ui,
                                            "explain_lang_chip",
                                            Some("Answer in "),
                                            &current_tl,
                                        ) {
                                            chosen_lang = Some(lang);
                                        }
                                    } else {
                                        let src_name = language_display_name(
                                            output.detected_language.as_deref().unwrap_or("auto"),
                                        );
                                        static_chip(ui, &src_name, None);
                                        ui.label(
                                            RichText::new("→")
                                                .size(13.0)
                                                .color(theme::ACCENT_PICK),
                                        );
                                        if let Some(lang) = language_chip_dropdown(
                                            ui,
                                            "translate_lang_chip",
                                            None,
                                            &current_tl,
                                        ) {
                                            chosen_lang = Some(lang);
                                        }
                                    }
                                });
                                ui.add_space(12.0);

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
                                        let mut job = LayoutJob::default();
                                        job.wrap.max_width = ui.available_width();
                                        job.append(
                                            &output.primary_text,
                                            0.0,
                                            TextFormat {
                                                font_id: FontId::proportional(15.0),
                                                color: Color32::WHITE,
                                                line_height: Some(24.0),
                                                ..Default::default()
                                            },
                                        );
                                        ui.add(egui::Label::new(job).wrap().selectable(true));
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
                                            let mut job = LayoutJob::default();
                                            job.wrap.max_width = ui.available_width();
                                            job.append(
                                                raw_ocr.trim(),
                                                0.0,
                                                TextFormat {
                                                    font_id: FontId::proportional(13.0),
                                                    color: theme::TEXT_MUTED,
                                                    line_height: Some(20.0),
                                                    ..Default::default()
                                                },
                                            );
                                            ui.add(egui::Label::new(job).wrap().selectable(true));
                                        });
                                }

                                if is_explain {
                                    ui.add_space(16.0);
                                    if render_followup_input(ui, followup_input) {
                                        submit_followup = true;
                                    }
                                }
                            });
                            inner.response.rect.height()
                        });
                    measured = Some(scroll_out.inner);
                }
            }
        });

    if switch_to_formatted {
        app.apply_smart_format_ocr(ctx);
    } else if switch_to_raw {
        app.reset_ocr_text(ctx);
    }
    if let Some(lang) = chosen_lang {
        app.change_target_language(ctx, &lang);
    }
    if submit_followup {
        app.submit_explain_followup(ctx);
    }
    if open_config_clicked {
        app.open_config();
    }
    if fallback_translate {
        app.dispatch_processing(ctx, SnipAction::Translate, false);
    } else if let Some(act) = retry_action {
        app.dispatch_processing(ctx, act, false);
    }
    if dismiss_clicked {
        app.hide_popup(ctx);
    }

    measured
}

fn quick_ask_chip_btn(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(11.5),
        Color32::PLACEHOLDER,
    );
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 16.0, 24.0), Sense::click());
    let hovered = resp.hovered();
    let fill = if active {
        theme::ACCENT_TINT
    } else if hovered {
        theme::BG_PILL_HOVER
    } else {
        theme::BG_PILL
    };
    let ink = if active {
        theme::ACCENT_INLINE_CODE
    } else if hovered {
        Color32::WHITE
    } else {
        theme::TEXT_TERTIARY
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS_SM), fill);
    if active {
        p.rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS_SM),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 77, 46, 90)),
            StrokeKind::Inside,
        );
    }
    p.galley(
        Pos2::new(
            rect.left() + 8.0,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        ink,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

const QUICK_ASK_PREVIEW_MAX_W: f32 = 180.0;
const QUICK_ASK_PREVIEW_MAX_H: f32 = 64.0;

pub(crate) fn fit_preview_size(img_w: u32, img_h: u32, max_w: f32, max_h: f32) -> Vec2 {
    if img_w == 0 || img_h == 0 || max_w <= 0.0 || max_h <= 0.0 {
        return Vec2::new(24.0_f32.min(max_w.max(0.0)), 16.0_f32.min(max_h.max(0.0)));
    }
    let wf = img_w as f32;
    let hf = img_h as f32;
    let scale = (max_w / wf).min(max_h / hf).min(1.0);
    let w = (wf * scale).clamp(24.0_f32.min(max_w), max_w);
    let h = (hf * scale).clamp(16.0_f32.min(max_h), max_h);
    Vec2::new(w, h)
}

fn quick_ask_preview_title(raw_label: &str) -> &str {
    if raw_label.starts_with("Snip") {
        "Snip"
    } else if raw_label.starts_with("Clipboard") {
        "Clipboard image"
    } else {
        raw_label
    }
}

fn render_quick_ask_image_preview(
    ui: &mut egui::Ui,
    body_w: f32,
    raw_label: &str,
    preview: Option<&QuickAskPreview>,
) -> bool {
    let mut removed = false;
    let thumb_size = preview
        .map(|p| {
            fit_preview_size(
                p.dims.0,
                p.dims.1,
                QUICK_ASK_PREVIEW_MAX_W,
                QUICK_ASK_PREVIEW_MAX_H,
            )
        })
        .unwrap_or_else(|| Vec2::new(64.0, 44.0));
    let row_h = thumb_size.y.max(36.0);
    Frame::new()
        .fill(theme::BG_CARD)
        .stroke(Stroke::new(1.0, theme::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(theme::RADIUS_MD))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            let inner_w = (body_w - 22.0).max(80.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.allocate_ui_with_layout(
                Vec2::new(inner_w, row_h),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;

                    let (thumb_rect, _) = ui.allocate_exact_size(thumb_size, Sense::hover());
                    let p = ui.painter();
                    let r = CornerRadius::same(theme::RADIUS_SM);
                    p.rect_filled(thumb_rect, r, theme::BG_WINDOW);
                    if let Some(prev) = preview {
                        let inner = thumb_rect.shrink(1.0);
                        if inner.width() > 0.0 && inner.height() > 0.0 {
                            p.image(
                                prev.texture.id(),
                                inner,
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        }
                    } else {
                        let bar = Color32::from_rgb(58, 61, 77);
                        p.rect_filled(
                            Rect::from_min_size(
                                thumb_rect.min + Vec2::new(8.0, 10.0),
                                Vec2::new(28.0, 4.0),
                            ),
                            CornerRadius::same(2),
                            bar,
                        );
                        p.rect_filled(
                            Rect::from_min_size(
                                thumb_rect.min + Vec2::new(8.0, 19.0),
                                Vec2::new(42.0, 4.0),
                            ),
                            CornerRadius::same(2),
                            bar,
                        );
                        p.rect_filled(
                            Rect::from_min_size(
                                thumb_rect.min + Vec2::new(8.0, 28.0),
                                Vec2::new(22.0, 4.0),
                            ),
                            CornerRadius::same(2),
                            Color32::from_rgb(45, 79, 122),
                        );
                    }
                    p.rect_stroke(
                        thumb_rect,
                        r,
                        Stroke::new(1.0, theme::BORDER_SUBTLE),
                        StrokeKind::Inside,
                    );

                    let title = quick_ask_preview_title(raw_label);
                    let dims_text = preview
                        .map(|p| format!("{} × {} px", p.dims.0, p.dims.1))
                        .unwrap_or_else(|| raw_label.to_string());
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(
                            RichText::new(title)
                                .size(12.5)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                        ui.label(
                            RichText::new(dims_text)
                                .size(11.5)
                                .color(theme::TEXT_MUTED),
                        );
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (btn_rect, btn_resp) =
                            ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
                        let hovered = btn_resp.hovered();
                        let p = ui.painter();
                        if hovered {
                            p.rect_filled(
                                btn_rect,
                                CornerRadius::same(theme::RADIUS_SM),
                                theme::BG_PILL_HOVER,
                            );
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        paint_close_icon(
                            p,
                            btn_rect.center(),
                            if hovered {
                                theme::TEXT_PRIMARY
                            } else {
                                theme::TEXT_MUTED
                            },
                        );
                        if btn_resp.on_hover_text("Remove attached image").clicked() {
                            removed = true;
                        }
                    });
                },
            );
        });
    removed
}

fn render_quick_ask_body(
    app: &mut SnipPopupApp,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
) -> Option<f32> {
    let body_w = ui.available_width().max(120.0);
    let has_last_crop = app.last_crop.is_some();
    let just_copied = app
        .copied_at
        .map(|t| t.elapsed() < COPY_FEEDBACK_DURATION)
        .unwrap_or(false);

    let mut escape_pressed = false;
    let mut submit_prompt = false;
    let mut stop_streaming = false;
    let mut attach_clipboard = false;
    let mut attach_last_snip = false;
    let mut remove_attachment = false;
    let mut copy_latest = false;
    let mut open_config = false;

    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        escape_pressed = true;
    }

    let measured_h = if let PopupContent::QuickAsk(state) = &mut app.content {
        let input_id = ui.make_persistent_id("quick_ask_prompt_input");
        let input_focused = ui.memory(|m| m.has_focus(input_id));

        if input_focused {
            ui.input_mut(|i| {
                let mut idx = 0;
                while idx < i.events.len() {
                    let is_plain_enter = matches!(
                        &i.events[idx],
                        egui::Event::Key {
                            key: egui::Key::Enter,
                            pressed: true,
                            modifiers,
                            ..
                        } if modifiers.matches_exact(egui::Modifiers::NONE)
                    );
                    if is_plain_enter {
                        i.events.remove(idx);
                        submit_prompt = true;
                    } else {
                        idx += 1;
                    }
                }
            });
        }

        let has_thread = !state.turns.is_empty() || state.is_streaming;
        let has_answer = state.latest_assistant_text().is_some();
        let image_attachment_label = match &state.pending_attachment {
            Some(AskAttachment::Image { label, .. }) => Some(label.clone()),
            _ => None,
        };
        let has_image_preview = image_attachment_label.is_some();
        let outer = ui.vertical(|ui| {
            ui.set_max_width(body_w);

            if has_thread {
                let preview_reserve = if has_image_preview { 96.0 } else { 0.0 };
                let max_thread_h = (QUICK_ASK_HEIGHT_MAX - 236.0 - preview_reserve).max(140.0);
                ScrollArea::vertical()
                    .id_salt("quick_ask_thread_scroll")
                    .max_height(max_thread_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_max_width(body_w);
                        for (idx, turn) in state.turns.iter().enumerate() {
                            if idx > 0 {
                                ui.add_space(10.0);
                            }
                            match turn.role {
                                AskRole::User => {
                                    Frame::new()
                                        .fill(theme::BG_PILL)
                                        .corner_radius(CornerRadius::same(theme::RADIUS_MD))
                                        .inner_margin(Margin::symmetric(10, 8))
                                        .show(ui, |ui| {
                                            let inner_w = (body_w - 20.0).max(80.0);
                                            ui.set_max_width(inner_w);
                                            if let Some(ref att) = turn.attachment {
                                                ui.label(
                                                    RichText::new(att.label())
                                                        .size(11.0)
                                                        .color(theme::ACCENT_INLINE_CODE),
                                                );
                                                ui.add_space(3.0);
                                            }
                                            let mut job = LayoutJob::default();
                                            job.wrap.max_width = inner_w;
                                            job.append(
                                                &turn.text,
                                                0.0,
                                                TextFormat {
                                                    font_id: FontId::proportional(13.0),
                                                    color: theme::TEXT_PRIMARY,
                                                    line_height: Some(20.0),
                                                    ..Default::default()
                                                },
                                            );
                                            ui.add(egui::Label::new(job).wrap().selectable(true));
                                        });
                                }
                                AskRole::Assistant => {
                                    render_v2_markdown(ui, &turn.text);
                                }
                            }
                        }

                        if state.is_streaming {
                            ui.add_space(10.0);
                            if let Some(ref partial) = state.streaming_text
                                && !partial.is_empty()
                            {
                                render_v2_markdown(ui, partial);
                            } else {
                                ui.label(
                                    RichText::new("Thinking…")
                                        .size(13.0)
                                        .color(theme::TEXT_TERTIARY),
                                );
                            }
                        }

                        if state.needs_scroll_to_bottom {
                            ui.scroll_to_cursor(Some(Align::BOTTOM));
                            state.needs_scroll_to_bottom = false;
                        }
                    });
                ui.add_space(10.0);
            }

            if let Some(ref err) = state.error {
                let needs_config = err.to_ascii_lowercase().contains("config.json")
                    || err.to_ascii_lowercase().contains("api key");
                Frame::new()
                    .fill(theme::WARN_BANNER_BG)
                    .stroke(Stroke::new(1.0, theme::WARN_BANNER_BORDER))
                    .corner_radius(CornerRadius::same(theme::RADIUS_MD))
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_min_width((body_w - 20.0).max(80.0));
                        ui.set_max_width((body_w - 20.0).max(80.0));
                        ui.add(
                            egui::Label::new(
                                RichText::new(err)
                                    .size(12.0)
                                    .color(theme::WARN_BANNER_TEXT),
                            )
                            .wrap(),
                        );
                        if needs_config {
                            ui.add_space(6.0);
                            if quick_ask_chip_btn(ui, "Open config.json", true).clicked() {
                                open_config = true;
                            }
                        }
                    });
                ui.add_space(8.0);
            }

            // Context attachment chips + stop/copy utility controls
            let show_chip_row = !has_image_preview || state.is_streaming || has_answer;
            if show_chip_row {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if !has_image_preview {
                        if let Some(ref att) = state.pending_attachment {
                            let chip_text = format!("{}  ×", att.label());
                            if quick_ask_chip_btn(ui, &chip_text, true)
                                .on_hover_text("Remove attached context")
                                .clicked()
                            {
                                remove_attachment = true;
                            }
                        } else {
                            if quick_ask_chip_btn(ui, "+ Clipboard", false)
                                .on_hover_text("Attach text or image from clipboard")
                                .clicked()
                            {
                                attach_clipboard = true;
                            }
                            let snip_tip = if has_last_crop {
                                "Attach your most recent snip"
                            } else {
                                "No recent snip yet"
                            };
                            if quick_ask_chip_btn(ui, "+ Last Snip", false)
                                .on_hover_text(snip_tip)
                                .clicked()
                            {
                                attach_last_snip = true;
                            }
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if state.is_streaming {
                            if quick_ask_chip_btn(ui, "Stop", true)
                                .on_hover_text("Stop streaming (Esc)")
                                .clicked()
                            {
                                stop_streaming = true;
                            }
                        } else if has_answer {
                            let label = if just_copied { "Copied" } else { "Copy" };
                            if quick_ask_chip_btn(ui, label, just_copied)
                                .on_hover_text("Copy latest answer")
                                .clicked()
                            {
                                copy_latest = true;
                            }
                        }
                    });
                });

                ui.add_space(8.0);
            }

            if let Some(ref img_label) = image_attachment_label {
                if render_quick_ask_image_preview(
                    ui,
                    body_w,
                    img_label,
                    state.pending_preview.as_ref(),
                ) {
                    remove_attachment = true;
                }
                ui.add_space(8.0);
            }

            // Auto-expanding multiline prompt composer
            let composer_stroke = if input_focused {
                Stroke::new(1.0, theme::BORDER_HIGHLIGHT)
            } else {
                Stroke::new(1.0, theme::BORDER_SUBTLE)
            };
            Frame::new()
                .fill(theme::BG_CARD)
                .stroke(composer_stroke)
                .corner_radius(CornerRadius::same(theme::RADIUS_MD))
                .inner_margin(Margin {
                    left: 12,
                    right: 8,
                    top: 8,
                    bottom: 8,
                })
                .show(ui, |ui| {
                    let inner_w = (body_w - 22.0).max(80.0);
                    ui.set_min_width(inner_w);
                    ui.set_max_width(inner_w);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let edit_w = (inner_w - 38.0).max(80.0);
                        let edit_box = ui.allocate_ui_with_layout(
                            Vec2::new(edit_w, 0.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_max_width(edit_w);
                                ScrollArea::vertical()
                                    .id_salt("quick_ask_input_scroll")
                                    .max_width(edit_w)
                                    .max_height(120.0)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        let resp = ui.add(
                                            egui::TextEdit::multiline(&mut state.draft)
                                                .id(input_id)
                                                .frame(Frame::NONE)
                                                .font(FontId::proportional(13.5))
                                                .text_color(theme::TEXT_PRIMARY)
                                                .hint_text(
                                                    RichText::new("Ask anything…")
                                                        .size(13.0)
                                                        .color(theme::TEXT_MUTED),
                                                )
                                                .desired_rows(2)
                                                .desired_width(edit_w)
                                                .return_key(Some(egui::KeyboardShortcut::new(
                                                    egui::Modifiers::SHIFT,
                                                    egui::Key::Enter,
                                                ))),
                                        );
                                        if state.needs_input_focus {
                                            resp.request_focus();
                                            if ui.memory(|m| m.has_focus(input_id)) {
                                                state.needs_input_focus = false;
                                                if !state.focus_logged {
                                                    state.focus_logged = true;
                                                    if let Some(t0) = state.summoned_at {
                                                        log::info!(
                                                            "[QuickAsk] summon-to-focused-caret={}ms",
                                                            t0.elapsed().as_millis()
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    });
                            },
                        );

                        let can_send = !state.draft.trim().is_empty();
                        let top_pad = (edit_box.response.rect.height() - 28.0).max(0.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            if top_pad > 0.0 {
                                ui.add_space(top_pad);
                            }
                            let (btn_rect, btn_resp) =
                                ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                            let fill = if !can_send {
                                theme::BG_PILL
                            } else if btn_resp.hovered() {
                                Color32::from_rgb(255, 96, 68)
                            } else {
                                theme::ACCENT_PICK
                            };
                            let icon_col = if can_send {
                                Color32::WHITE
                            } else {
                                theme::TEXT_MUTED
                            };
                            let p = ui.painter();
                            p.rect_filled(btn_rect, CornerRadius::same(theme::RADIUS_SM), fill);
                            paint_send_arrow(p, btn_rect.center(), icon_col);
                            if can_send && btn_resp.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            }
                            if btn_resp
                                .on_hover_text("Send (Enter · Shift+Enter for newline)")
                                .clicked()
                                && can_send
                            {
                                submit_prompt = true;
                            }
                        });
                    });
                });
        });

        if remove_attachment {
            state.pending_attachment = None;
            state.pending_preview = None;
            state.needs_input_focus = true;
        }

        Some(outer.response.rect.height())
    } else {
        None
    };

    if escape_pressed {
        app.handle_quick_ask_escape(ctx);
    } else if stop_streaming {
        app.abort_active_ask();
    } else if submit_prompt {
        app.submit_quick_ask(ctx);
    }
    if attach_clipboard {
        app.attach_clipboard_to_quick_ask(ctx);
    } else if attach_last_snip {
        app.attach_last_snip_to_quick_ask(ctx);
    }
    if copy_latest {
        app.copy_primary_result(ctx);
    }
    if open_config {
        app.open_config();
    }

    measured_h
}

fn segment_tab(ui: &mut egui::Ui, label: &str, active: bool) -> bool {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.0), Color32::PLACEHOLDER);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 20.0, 24.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if active {
        p.rect_filled(rect, CornerRadius::same(theme::RADIUS_SM), theme::BG_PILL_ACTIVE);
    }
    let ink = if active {
        Color32::WHITE
    } else if hovered {
        theme::TEXT_SECONDARY
    } else {
        theme::TEXT_MUTED
    };
    p.galley(
        Pos2::new(rect.center().x - galley.size().x * 0.5, rect.center().y - galley.size().y * 0.5),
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

/// Renders Explain Markdown matching v2 mock: crisp white headings, vermilion bullet dots,
/// vermilion-tinted inline `code` pills, and `#131317` syntax-highlighted fenced code blocks.
fn render_v2_markdown(ui: &mut egui::Ui, md: &str) {
    let content_w = ui.available_width().max(80.0);
    let lines: Vec<&str> = md.lines().collect();
    let mut i = 0usize;
    let mut first_block = true;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block
        if trimmed.starts_with("```") {
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            let code = code_lines.join("\n");
            if !first_block {
                ui.add_space(16.0);
            }
            first_block = false;
            Frame::new()
                .fill(theme::BG_CARD)
                .corner_radius(CornerRadius::same(theme::RADIUS_MD))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    let code_w = (content_w - 24.0).max(60.0);
                    ui.set_min_width(code_w);
                    ui.set_max_width(code_w);
                    let job = ocr_highlight::build_code_block_layout_job(&code, code_w);
                    ui.add(egui::Label::new(job).wrap().selectable(true));
                });
            continue;
        }

        // Heading (# / ## / ###)
        if let Some(heading) = trimmed
            .strip_prefix("### ")
            .or_else(|| trimmed.strip_prefix("## "))
            .or_else(|| trimmed.strip_prefix("# "))
        {
            if !first_block {
                ui.add_space(12.0);
            }
            first_block = false;
            let mut job = LayoutJob::default();
            job.wrap.max_width = content_w;
            job.append(
                heading.trim(),
                0.0,
                TextFormat {
                    font_id: FontId::proportional(15.0),
                    color: Color32::WHITE,
                    line_height: Some(24.0),
                    ..Default::default()
                },
            );
            ui.add(egui::Label::new(job).wrap().selectable(true));
            i += 1;
            continue;
        }

        // Bullet list items (`- ` or `* `)
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
            if !first_block {
                ui.add_space(8.0);
            }
            first_block = false;
            let mut item_idx = 0usize;
            while i < lines.len() {
                let t = lines[i].trim();
                let Some(item_text) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) else {
                    break;
                };
                if item_idx > 0 {
                    ui.add_space(4.0);
                }
                item_idx += 1;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let (dot_rect, _) =
                        ui.allocate_exact_size(Vec2::new(16.0, 22.0), Sense::hover());
                    ui.painter().circle_filled(
                        Pos2::new(dot_rect.left() + 4.5, dot_rect.top() + 11.5),
                        2.5,
                        theme::ACCENT_PICK,
                    );
                    let text_w = (content_w - 16.0).max(60.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(text_w, 0.0),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_max_width(text_w);
                            let job = build_inline_md_job(item_text, text_w);
                            ui.add(egui::Label::new(job).wrap().selectable(true));
                        },
                    );
                });
                i += 1;
            }
            continue;
        }

        // Paragraph (collect consecutive non-empty plain lines)
        let mut para = Vec::new();
        while i < lines.len() {
            let t = lines[i].trim();
            if t.is_empty()
                || t.starts_with("```")
                || t.starts_with("# ")
                || t.starts_with("## ")
                || t.starts_with("### ")
                || t.starts_with("- ")
                || t.starts_with("* ")
            {
                break;
            }
            para.push(t);
            i += 1;
        }
        if !first_block {
            ui.add_space(4.0);
        }
        first_block = false;
        let joined = para.join(" ");
        let job = build_inline_md_job(&joined, content_w);
        ui.add(egui::Label::new(job).wrap().selectable(true));
    }
}

fn build_inline_md_job(text: &str, max_width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = max_width;

    let base_fmt = TextFormat {
        font_id: FontId::proportional(13.5),
        color: Color32::from_rgb(212, 212, 216), // #D4D4D8
        line_height: Some(22.0),
        ..Default::default()
    };
    let bold_fmt = TextFormat {
        font_id: FontId::proportional(13.5),
        color: Color32::WHITE,
        line_height: Some(22.0),
        ..Default::default()
    };
    let code_fmt = TextFormat {
        font_id: FontId::monospace(12.0),
        color: theme::ACCENT_INLINE_CODE,
        background: theme::ACCENT_TINT,
        ..Default::default()
    };

    let mut rest = text;
    while !rest.is_empty() {
        let next_tick = rest.find('`');
        let next_bold = rest.find("**");

        let pick_code = match (next_tick, next_bold) {
            (Some(t), Some(b)) => t < b,
            (Some(_), None) => true,
            _ => false,
        };

        if pick_code {
            let idx = next_tick.unwrap();
            if idx > 0 {
                job.append(&rest[..idx], 0.0, base_fmt.clone());
            }
            let after = &rest[idx + 1..];
            if let Some(end) = after.find('`') {
                let code = &after[..end];
                job.append(&format!(" {code} "), 0.0, code_fmt.clone());
                rest = &after[end + 1..];
                continue;
            }
            job.append("`", 0.0, base_fmt.clone());
            rest = after;
        } else if let Some(idx) = next_bold {
            if idx > 0 {
                job.append(&rest[..idx], 0.0, base_fmt.clone());
            }
            let after = &rest[idx + 2..];
            if let Some(end) = after.find("**") {
                job.append(&after[..end], 0.0, bold_fmt.clone());
                rest = &after[end + 2..];
                continue;
            }
            job.append("**", 0.0, base_fmt.clone());
            rest = after;
        } else {
            job.append(rest, 0.0, base_fmt.clone());
            break;
        }
    }

    job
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
        } => (*is_streaming, Some(short_provider_display(&output.provider_label))),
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

/// Renders the v2 compact `360×64` headerless Copy / Notice toast matching `toast-v1.png`.
pub(crate) fn render_v2_toast(
    app: &mut SnipPopupApp,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    hovered: bool,
) {
    let mut trigger_new_snip = false;
    let mut pin_copied = false;
    let mut save_copied = false;
    let mut copy_recording = false;
    let mut open_recording = false;
    let mut reveal_recording = false;
    let mut dismiss = false;

    let toast_bg = Color32::from_rgb(20, 20, 25); // #141419

    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(toast_bg))
        .show(ui, |ui| {
            let full_rect = ui.max_rect();
            let PopupContent::Toast {
                kind,
                total,
                remaining,
                ..
            } = &app.content
            else {
                return;
            };

            let progress = if total.as_secs_f32() > 0.0 {
                (remaining.as_secs_f32() / total.as_secs_f32()).clamp(0.0, 1.0)
            } else {
                0.0
            };

            Frame::new()
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;

                        match kind {
                            ToastKind::Ready {
                                hotkey,
                                override_print_screen,
                            } => {
                                paint_ready_toast_badge(ui);

                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(
                                        RichText::new("Reticle is ready")
                                            .size(13.5)
                                            .strong()
                                            .color(theme::TEXT_PRIMARY),
                                    );
                                    if hovered {
                                        ui.label(
                                            RichText::new("Running in system tray")
                                                .size(12.0)
                                                .color(theme::TEXT_MUTED),
                                        );
                                    } else {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            ui.label(
                                                RichText::new("Press")
                                                    .size(12.0)
                                                    .color(theme::TEXT_MUTED),
                                            );
                                            let pretty_hk = hotkey.replace('+', " ");
                                            paint_kbd_chip(ui, &pretty_hk);
                                            if *override_print_screen
                                                && !crate::hotkey::is_bare_print_screen_spec(hotkey)
                                            {
                                                ui.label(
                                                    RichText::new("or")
                                                        .size(12.0)
                                                        .color(theme::TEXT_MUTED),
                                                );
                                                paint_kbd_chip(ui, "PrtSc");
                                            }
                                            ui.label(
                                                RichText::new("to snip")
                                                    .size(12.0)
                                                    .color(theme::TEXT_MUTED),
                                            );
                                        });
                                    }
                                });

                                if hovered {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing.x = 2.0;
                                        if toast_icon_btn(ui, true, "Dismiss", paint_close_icon) {
                                            dismiss = true;
                                        }
                                        if toast_icon_btn(ui, false, "New snip", paint_area_icon) {
                                            trigger_new_snip = true;
                                        }
                                    });
                                }
                            }
                            ToastKind::CopiedImage { cropped, thumb } => {
                                paint_image_toast_thumb(ui, thumb.as_ref());

                                let dims = format!("{} × {}", cropped.width, cropped.height);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(
                                        RichText::new("Copied to clipboard")
                                            .size(13.5)
                                            .strong()
                                            .color(theme::TEXT_PRIMARY),
                                    );
                                    if hovered {
                                        ui.label(
                                            RichText::new(dims)
                                                .size(12.0)
                                                .color(theme::TEXT_MUTED),
                                        );
                                    } else {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            ui.label(
                                                RichText::new(format!("{dims} ·"))
                                                    .size(12.0)
                                                    .color(theme::TEXT_MUTED),
                                            );
                                            paint_kbd_chip(ui, "Ctrl V");
                                            ui.label(
                                                RichText::new("to paste")
                                                    .size(12.0)
                                                    .color(theme::TEXT_MUTED),
                                            );
                                        });
                                    }
                                });

                                if hovered {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing.x = 2.0;
                                        if toast_icon_btn(ui, true, "Dismiss", paint_close_icon) {
                                            dismiss = true;
                                        }
                                        if toast_icon_btn(ui, false, "Save PNG", paint_download_icon)
                                        {
                                            save_copied = true;
                                        }
                                        if toast_icon_btn(ui, false, "Pin to screen", paint_pin_icon)
                                        {
                                            pin_copied = true;
                                        }
                                        if toast_icon_btn(
                                            ui,
                                            false,
                                            "New snip",
                                            paint_highlight_tool_icon,
                                        ) {
                                            trigger_new_snip = true;
                                        }
                                    });
                                }
                            }
                            ToastKind::RecordingDone { artifact, thumb } => {
                                paint_recording_toast_badge(
                                    ui,
                                    thumb.as_ref(),
                                    artifact.warning.is_some(),
                                );

                                let secs = artifact.duration.as_secs();
                                let dur = format!("{:02}:{:02}", secs / 60, secs % 60);
                                let size_str = format_file_size(artifact.size_bytes);
                                let meta = format!(
                                    "{dur} · {size_str} · {}×{}",
                                    artifact.width, artifact.height
                                );
                                let title = if artifact.copied_to_clipboard {
                                    "Recording copied"
                                } else {
                                    "Recording saved"
                                };

                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(
                                        RichText::new(title)
                                            .size(13.5)
                                            .strong()
                                            .color(theme::TEXT_PRIMARY),
                                    );
                                    if hovered || !artifact.copied_to_clipboard {
                                        ui.label(
                                            RichText::new(&meta)
                                                .size(12.0)
                                                .color(theme::TEXT_MUTED),
                                        );
                                    } else {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            ui.label(
                                                RichText::new(format!("{dur} · {size_str} ·"))
                                                    .size(12.0)
                                                    .color(theme::TEXT_MUTED),
                                            );
                                            paint_kbd_chip(ui, "Ctrl V");
                                            ui.label(
                                                RichText::new("to paste")
                                                    .size(12.0)
                                                    .color(theme::TEXT_MUTED),
                                            );
                                        });
                                    }
                                    if let Some(ref warn) = artifact.warning {
                                        ui.label(
                                            RichText::new(warn)
                                                .size(11.0)
                                                .color(Color32::from_rgb(245, 194, 107)),
                                        );
                                    }
                                });

                                if hovered {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing.x = 2.0;
                                        if toast_icon_btn(ui, true, "Dismiss", paint_close_icon) {
                                            dismiss = true;
                                        }
                                        if toast_icon_btn(
                                            ui,
                                            false,
                                            "Show in folder",
                                            paint_folder_icon,
                                        ) {
                                            reveal_recording = true;
                                        }
                                        if toast_icon_btn(ui, false, "Open video", paint_play_icon)
                                        {
                                            open_recording = true;
                                        }
                                        if toast_icon_btn(ui, false, "Copy file", paint_copy_icon) {
                                            copy_recording = true;
                                        }
                                    });
                                }
                            }
                            ToastKind::Notice {
                                title,
                                message,
                                is_warning,
                            } => {
                                paint_notice_toast_badge(ui, *is_warning);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(
                                        RichText::new(title)
                                            .size(13.5)
                                            .strong()
                                            .color(theme::TEXT_PRIMARY),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(message)
                                                .size(12.0)
                                                .color(theme::TEXT_MUTED),
                                        )
                                        .wrap(),
                                    );
                                });
                                if hovered {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if toast_icon_btn(ui, true, "Dismiss", paint_close_icon) {
                                            dismiss = true;
                                        }
                                    });
                                }
                            }
                        }
                    });
                });

            // Smooth 2px vermilion linear-gradient countdown bar along the bottom edge (pauses on hover)
            if !hovered && progress > 0.005 {
                paint_toast_progress_bar(ui.painter(), full_rect, progress);
            }
        });

    if dismiss {
        app.hide_popup(ctx);
    } else if pin_copied {
        app.pin_copied_toast_image(ctx);
    } else if save_copied {
        app.save_copied_toast_image(ctx);
    } else if trigger_new_snip {
        app.trigger_snip_overlay(ctx);
    } else if copy_recording {
        app.copy_recording_toast_file(ctx);
    } else if open_recording {
        app.open_recording_toast_file(ctx);
    } else if reveal_recording {
        app.reveal_recording_toast_file(ctx);
    }
}

fn format_file_size(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    if bytes as f64 >= MIB {
        format!("{:.1} MB", bytes as f64 / MIB)
    } else {
        format!("{:.0} KB", (bytes as f64 / KIB).max(1.0))
    }
}

fn paint_recording_toast_badge(
    ui: &mut egui::Ui,
    thumb: Option<&egui::TextureHandle>,
    has_warning: bool,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
    let p = ui.painter();
    let r = CornerRadius::same(theme::RADIUS_MD);
    p.rect_filled(rect, r, Color32::from_rgb(24, 24, 30));
    if let Some(tex) = thumb {
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        p.image(tex.id(), rect.shrink(1.0), uv, Color32::WHITE);
        // Subtle dark scrim + mini play mark so the thumbnail immediately reads as a video frame.
        p.circle_filled(rect.center(), 9.0, Color32::from_black_alpha(135));
        let c = rect.center();
        p.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(c.x - 2.6, c.y - 4.0),
                Pos2::new(c.x - 2.6, c.y + 4.0),
                Pos2::new(c.x + 4.2, c.y),
            ],
            Color32::from_white_alpha(235),
            Stroke::NONE,
        ));
    } else {
        paint_video_icon(p, rect.center(), Color32::from_rgb(255, 77, 46));
    }
    p.rect_stroke(
        rect,
        r,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 24)),
        StrokeKind::Inside,
    );
    if has_warning {
        let badge = Pos2::new(rect.max.x - 5.0, rect.max.y - 5.0);
        p.circle_filled(badge, 6.0, Color32::from_rgb(245, 194, 107));
    } else {
        paint_toast_ok_badge(p, rect);
    }
}

fn paint_folder_icon(p: &egui::Painter, c: Pos2, color: Color32) {
    let st = Stroke::new(1.4, color);
    let body = Rect::from_center_size(c + Vec2::new(0.0, 1.5), Vec2::new(13.0, 9.0));
    p.rect_stroke(body, CornerRadius::same(2), st, StrokeKind::Inside);
    p.line_segment(
        [
            Pos2::new(body.min.x + 1.0, body.min.y),
            Pos2::new(body.min.x + 3.0, body.min.y - 2.5),
        ],
        st,
    );
    p.line_segment(
        [
            Pos2::new(body.min.x + 3.0, body.min.y - 2.5),
            Pos2::new(body.min.x + 6.5, body.min.y - 2.5),
        ],
        st,
    );
    p.line_segment(
        [
            Pos2::new(body.min.x + 6.5, body.min.y - 2.5),
            Pos2::new(body.min.x + 8.0, body.min.y),
        ],
        st,
    );
}

fn paint_ready_toast_badge(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
    let p = ui.painter();
    let r = CornerRadius::same(theme::RADIUS_MD);
    p.rect_filled(rect, r, Color32::from_rgb(24, 24, 31));
    p.rect_stroke(
        rect,
        r,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 20)),
        StrokeKind::Inside,
    );
    let tex = crate::ui::brand::header_mark_texture(ui.ctx());
    let logo_rect = Rect::from_center_size(rect.center(), Vec2::splat(22.0));
    p.image(
        tex.id(),
        logo_rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
    paint_toast_ok_badge(p, rect);
}

fn paint_image_toast_thumb(ui: &mut egui::Ui, thumb: Option<&egui::TextureHandle>) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
    let p = ui.painter();
    let r = CornerRadius::same(theme::RADIUS_MD);
    p.rect_filled(rect, r, Color32::from_rgb(24, 26, 36));
    if let Some(tex) = thumb {
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        let inner = rect.shrink(1.0);
        p.image(tex.id(), inner, uv, Color32::WHITE);
    } else {
        // Clean dark UI skeleton lines matching toast-v1.png fallback
        let bar = Color32::from_rgb(58, 61, 77);
        p.rect_filled(
            Rect::from_min_size(rect.min + Vec2::new(6.0, 8.0), Vec2::new(18.0, 3.0)),
            CornerRadius::same(2),
            bar,
        );
        p.rect_filled(
            Rect::from_min_size(rect.min + Vec2::new(6.0, 15.0), Vec2::new(28.0, 3.0)),
            CornerRadius::same(2),
            bar,
        );
        p.rect_filled(
            Rect::from_min_size(rect.min + Vec2::new(6.0, 21.0), Vec2::new(20.0, 3.0)),
            CornerRadius::same(2),
            bar,
        );
        p.rect_filled(
            Rect::from_min_size(rect.min + Vec2::new(6.0, 28.0), Vec2::new(14.0, 3.0)),
            CornerRadius::same(2),
            Color32::from_rgb(45, 79, 122),
        );
    }
    p.rect_stroke(
        rect,
        r,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 20)),
        StrokeKind::Inside,
    );
    paint_toast_ok_badge(p, rect);
}

fn paint_notice_toast_badge(ui: &mut egui::Ui, is_warning: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
    let p = ui.painter();
    let r = CornerRadius::same(theme::RADIUS_MD);
    let c = rect.center();
    if is_warning {
        p.rect_filled(rect, r, theme::WARN_ICON_BG);
        p.rect_stroke(
            rect,
            r,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(224, 154, 18, 72)),
            StrokeKind::Inside,
        );
        p.line_segment(
            [Pos2::new(c.x, c.y - 5.0), Pos2::new(c.x, c.y + 1.0)],
            Stroke::new(2.0, theme::WARN_TEXT),
        );
        p.circle_filled(Pos2::new(c.x, c.y + 5.0), 1.3, theme::WARN_TEXT);
    } else {
        p.rect_filled(rect, r, theme::OK_EMERALD_BG);
        p.rect_stroke(
            rect,
            r,
            Stroke::new(1.0, theme::OK_EMERALD_BORDER),
            StrokeKind::Inside,
        );
        let s = Stroke::new(2.0, theme::OK_EMERALD);
        p.line_segment([Pos2::new(c.x - 4.5, c.y + 0.5), Pos2::new(c.x - 1.0, c.y + 4.0)], s);
        p.line_segment([Pos2::new(c.x - 1.0, c.y + 4.0), Pos2::new(c.x + 5.2, c.y - 3.6)], s);
    }
}

/// Bottom-right 16×16 green circle check badge with 2px dark `#141419` cutout ring (`.ok`).
fn paint_toast_ok_badge(p: &egui::Painter, thumb: Rect) {
    let c = Pos2::new(thumb.right() - 7.0, thumb.bottom() - 7.0);
    p.circle_filled(c, 10.0, Color32::from_rgb(20, 20, 25));
    p.circle_filled(c, 8.0, theme::OK_EMERALD);
    let s = Stroke::new(2.0, Color32::from_rgb(6, 33, 15));
    p.line_segment([Pos2::new(c.x - 3.2, c.y + 0.2), Pos2::new(c.x - 0.8, c.y + 2.6)], s);
    p.line_segment([Pos2::new(c.x - 0.8, c.y + 2.6), Pos2::new(c.x + 3.4, c.y - 2.2)], s);
}

fn paint_kbd_chip(ui: &mut egui::Ui, label: &str) {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::monospace(10.5),
        theme::TEXT_TERTIARY,
    );
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 8.0, 17.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(
        rect,
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(255, 255, 255, 15),
    );
    p.galley(
        Pos2::new(rect.left() + 4.0, rect.center().y - galley.size().y * 0.5),
        galley,
        theme::TEXT_TERTIARY,
    );
}

fn toast_icon_btn(
    ui: &mut egui::Ui,
    muted: bool,
    tooltip: &str,
    paint_icon: fn(&egui::Painter, Pos2, Color32),
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if hovered {
        p.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_MD),
            theme::BG_OVERLAY_BTN_ON,
        );
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let fg = if hovered {
        Color32::WHITE
    } else if muted {
        theme::TEXT_MUTED
    } else {
        Color32::from_rgb(212, 212, 216)
    };
    paint_icon(p, rect.center(), fg);
    resp.on_hover_text(tooltip).clicked()
}

fn paint_toast_progress_bar(p: &egui::Painter, full_rect: Rect, progress: f32) {
    let x0 = full_rect.left();
    let x1 = x0 + full_rect.width() * progress;
    let y0 = full_rect.bottom() - 2.0;
    let y1 = full_rect.bottom();
    let left_col = Color32::TRANSPARENT;
    let right_col = Color32::from_rgba_unmultiplied(255, 77, 46, 178);
    let mut mesh = egui::Mesh::default();
    let v0 = mesh.vertices.len() as u32;
    mesh.colored_vertex(Pos2::new(x0, y0), left_col);
    mesh.colored_vertex(Pos2::new(x1, y0), right_col);
    mesh.colored_vertex(Pos2::new(x1, y1), right_col);
    mesh.colored_vertex(Pos2::new(x0, y1), left_col);
    mesh.add_triangle(v0, v0 + 1, v0 + 2);
    mesh.add_triangle(v0, v0 + 2, v0 + 3);
    p.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::ui::popup::{
        build_quick_ask_preview, POPUP_WIDTH, QUICK_ASK_HEIGHT_MAX, QUICK_ASK_POPUP_WIDTH,
    };
    use crate::ui::tray::TrayController;
    use crate::ui::UiEvent;
    use std::sync::{mpsc, Arc, OnceLock};

    fn test_popup_with_error(ctx: &egui::Context) -> (SnipPopupApp, ()) {
        let (tx, rx) = mpsc::channel::<UiEvent>();
        let slot = Arc::new(OnceLock::new());
        let _ = slot.set(ctx.clone());
        let mut app = SnipPopupApp::new_for_test(
            ctx,
            AppConfig::default(),
            std::env::temp_dir().join("snip-ui-test-config.json"),
            tx,
            rx,
            slot,
            TrayController::noop(),
        );
        app.content = PopupContent::Error {
            title: "API Key Required".to_string(),
            message: "Explain Code requires a BYOK API key in config.json".to_string(),
        };
        (app, ())
    }

    fn run_frame(ctx: &egui::Context, app: &mut SnipPopupApp, input: egui::RawInput) {
        let mut out = ctx.run_ui(input, |ui| render_popup(app, ui, &ctx.clone()));
        out.textures_delta.clear();
    }

    fn simulate_click(ctx: &egui::Context, app: &mut SnipPopupApp, pos: Pos2) {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 176.0));
        let mut down = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        down.events.push(egui::Event::PointerMoved(pos));
        down.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        run_frame(ctx, app, down);

        let mut up = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        up.events.push(egui::Event::PointerMoved(pos));
        up.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        run_frame(ctx, app, up);
    }

    #[test]
    fn header_pin_and_close_buttons_are_clickable_and_not_blocked_by_header_drag() {
        let ctx = egui::Context::default();
        let (mut app, _rt) = test_popup_with_error(&ctx);
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 176.0));

        let init = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        run_frame(&ctx, &mut app, init);
        assert!(!app.pinned);

        // Width 400, right margin 10, close 32 (center 374), gap 8, pin 32 (center 334)
        let pin_pos = Pos2::new(POPUP_WIDTH - 10.0 - 32.0 - 8.0 - 16.0, HEADER_HEIGHT * 0.5);
        simulate_click(&ctx, &mut app, pin_pos);
        assert!(app.pinned, "Pin button click must toggle pinned=true");

        let close_pos = Pos2::new(POPUP_WIDTH - 10.0 - 16.0, HEADER_HEIGHT * 0.5);
        simulate_click(&ctx, &mut app, close_pos);
        assert!(
            matches!(app.content, PopupContent::Hidden),
            "Close (×) button click must hide popup"
        );
    }

    #[test]
    fn ocr_view_renders_inline_editor_and_supports_smart_format_join_and_reset() {
        let ctx = egui::Context::default();
        let (mut app, _rt) = test_popup_with_error(&ctx);
        let raw = "Hello   wor-\nld ,\nnext line .";
        app.content = PopupContent::Ocr {
            text: raw.to_string(),
            raw_text: raw.to_string(),
            format_kind: None,
            format_badge: None,
            ai_enhancing: false,
            user_edited: false,
            is_formatted_view: false,
        };
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 240.0));
        run_frame(
            &ctx,
            &mut app,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
        );

        app.apply_smart_format_ocr(&ctx);
        match &app.content {
            PopupContent::Ocr {
                text,
                format_badge,
                is_formatted_view,
                ..
            } => {
                assert_eq!(text, "Hello world, next line.");
                assert_eq!(*format_badge, Some("Prose"));
                assert!(*is_formatted_view);
            }
            _ => panic!("expected Ocr content"),
        }

        run_frame(
            &ctx,
            &mut app,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
        );
        app.reset_ocr_text(&ctx);
        match &app.content {
            PopupContent::Ocr {
                text,
                format_badge,
                is_formatted_view,
                ..
            } => {
                assert_eq!(text, raw);
                assert_eq!(*format_badge, None);
                assert!(!*is_formatted_view);
            }
            _ => panic!("expected Ocr content"),
        }
    }

    #[test]
    fn detects_code_language_and_human_language_names() {
        assert_eq!(language_display_name("ja"), "Japanese");
        assert_eq!(language_display_name("en"), "English");
        assert_eq!(language_display_name("auto"), "Auto");
        assert_eq!(
            detect_code_language("Intro\n```rust\nlet x = 1;\n```").map(|(l, _)| l),
            Some("Rust")
        );
        assert_eq!(short_provider_display("OpenRouter · Claude"), "Claude");
    }

    #[test]
    fn explain_long_bullets_wrap_within_popup_width() {
        let ctx = egui::Context::default();
        let (mut app, _rt) = test_popup_with_error(&ctx);
        app.active_action = SnipAction::ExplainCode;
        app.content = PopupContent::Result {
            output: crate::providers::SnipOutput {
                primary_text: "\
**What it does**: Reports that a `wincast` instance was stopped.\n\
\n\
**How it works**:\n\
- Terminated the running `wincast` process with PID `35316` and verified clean shutdown.\n\
- Compared it with the startup target `C:\\Users\\PC\\Desktop\\very-long-folder-name\\wincast.exe` before replacing.\n\
- The startup entry still launches the stale binary until the Desktop copy is overwritten."
                    .to_string(),
                original_text: None,
                detected_language: None,
                provider_label: "OpenAI (hy4flash)".to_string(),
                warning: None,
                is_markdown: true,
            },
            is_streaming: false,
        };

        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 520.0));
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| render_popup(&mut app, ui, &ctx.clone()),
        );
        out.textures_delta.clear();

        let max_shape_right = out
            .shapes
            .iter()
            .map(|s| s.shape.visual_bounding_rect().right())
            .fold(0.0f32, f32::max);
        assert!(
            max_shape_right <= POPUP_WIDTH + 1.0,
            "wrapped markdown bullets and follow-up bar must stay within POPUP_WIDTH ({POPUP_WIDTH}px), got max right={max_shape_right:.1}px"
        );
        assert!(
            app.current_height > 290.0,
            "multi-line wrapped bullets should expand popup height beyond single-line height, got {:.1}",
            app.current_height
        );
    }

    #[test]
    fn quick_ask_focuses_input_on_frame_one_and_distinguishes_enter_vs_shift_enter() {
        let ctx = egui::Context::default();
        let (mut app, _rt) = test_popup_with_error(&ctx);
        app.content = PopupContent::QuickAsk(QuickAskState::new(None, None));
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 220.0));

        // Frame 1: needs_input_focus focuses the Quick Ask TextEdit
        run_frame(
            &ctx,
            &mut app,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
        );
        let focused_id = ctx.memory(|m| m.focused());
        assert!(
            focused_id.is_some(),
            "Quick Ask TextEdit must receive focus on frame 1"
        );

        // Type text + Shift+Enter -> inserts newline without submitting
        if let PopupContent::QuickAsk(state) = &mut app.content {
            state.draft = "line1".to_string();
        }
        let mut shift_enter = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        shift_enter.events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        });
        run_frame(&ctx, &mut app, shift_enter);
        match &app.content {
            PopupContent::QuickAsk(state) => {
                assert!(
                    state.turns.is_empty(),
                    "Shift+Enter must NOT submit the prompt"
                );
                assert!(
                    state.draft.contains('\n'),
                    "Shift+Enter must insert a newline into draft, got {:?}",
                    state.draft
                );
            }
            _ => panic!("expected QuickAsk content"),
        }

        // Plain Enter -> submits (here without API key, sets friendly error) and retains focus
        let mut plain_enter = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        plain_enter.events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        run_frame(&ctx, &mut app, plain_enter);
        assert!(
            ctx.memory(|m| m.focused()).is_some(),
            "Plain Enter submit must retain input focus"
        );
        match &app.content {
            PopupContent::QuickAsk(state) => {
                assert!(
                    state
                        .error
                        .as_deref()
                        .is_some_and(|e| e.contains("config.json")),
                    "Plain Enter should trigger submit_quick_ask (showing missing-key error when unconfigured)"
                );
            }
            _ => panic!("expected QuickAsk content"),
        }
    }

    #[test]
    fn quick_ask_escape_cancels_streaming_first_then_closes_popup() {
        let ctx = egui::Context::default();
        let (mut app, _rt) = test_popup_with_error(&ctx);
        let mut state = QuickAskState::new(None, None);
        state.is_streaming = true;
        state.streaming_text = Some("Partial answer".to_string());
        app.content = PopupContent::QuickAsk(state);
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 260.0));

        // First Escape while streaming -> stops streaming, stays open
        let mut esc1 = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        esc1.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        run_frame(&ctx, &mut app, esc1);
        match &app.content {
            PopupContent::QuickAsk(state) => {
                assert!(!state.is_streaming, "First Escape must abort streaming");
            }
            _ => panic!("Popup should stay open after cancelling an active stream"),
        }

        // Second Escape while idle -> closes popup
        let mut esc2 = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        esc2.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        run_frame(&ctx, &mut app, esc2);
        assert!(
            matches!(app.content, PopupContent::Hidden),
            "Second Escape while idle must hide popup"
        );
    }

    #[test]
    fn quick_ask_long_markdown_and_code_wrap_within_popup_width() {
        use crate::providers::AskTurn;

        let ctx = egui::Context::default();
        let (mut app, _rt) = test_popup_with_error(&ctx);
        let mut state = QuickAskState::new(None, None);
        state.turns.push(AskTurn {
            role: AskRole::User,
            text: "explain what test() does with very_long_identifier_name_that_should_wrap_cleanly".to_string(),
            attachment: None,
        });
        state.turns.push(AskTurn {
            role: AskRole::Assistant,
            text: "\
**Summary**: `test()` initializes the worker pool and drains pending jobs.\n\
\n\
- Uses `Arc<Mutex<Vec<String>>>` to share state across spawned Tokio tasks without data races.\n\
- Logs completion timing for `C:\\Users\\PC\\Desktop\\very-long-workspace-folder\\reticle.exe`.\n\
\n\
```rust\n\
pub fn test_very_long_function_signature_for_wrapping(input: &str) -> Result<String, std::io::Error> {\n\
    Ok(input.trim().to_string())\n\
}\n\
```"
                .to_string(),
            attachment: None,
        });
        app.content = PopupContent::QuickAsk(state);

        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 520.0));
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| render_popup(&mut app, ui, &ctx.clone()),
        );
        out.textures_delta.clear();

        let max_shape_right = out
            .shapes
            .iter()
            .map(|s| s.shape.visual_bounding_rect().right())
            .fold(0.0f32, f32::max);
        assert!(
            max_shape_right <= POPUP_WIDTH + 1.0,
            "Quick Ask thread and code blocks must stay within POPUP_WIDTH ({POPUP_WIDTH}px), got max right={max_shape_right:.1}px"
        );
    }

    #[test]
    fn quick_ask_preview_preserves_aspect_ratio_and_bounds_for_wide_normal_and_tall() {
        let wide = fit_preview_size(1200, 120, QUICK_ASK_PREVIEW_MAX_W, QUICK_ASK_PREVIEW_MAX_H);
        assert_eq!(wide, Vec2::new(180.0, 18.0));
        assert!((wide.x / wide.y - 10.0).abs() < 0.01);

        let normal = fit_preview_size(600, 400, QUICK_ASK_PREVIEW_MAX_W, QUICK_ASK_PREVIEW_MAX_H);
        assert_eq!(normal, Vec2::new(96.0, 64.0));
        assert!((normal.x / normal.y - 1.5).abs() < 0.01);

        let tall = fit_preview_size(240, 900, QUICK_ASK_PREVIEW_MAX_W, QUICK_ASK_PREVIEW_MAX_H);
        assert_eq!(tall, Vec2::new(24.0, 64.0));

        for (w, h, expected) in [
            (1200u32, 120u32, wide),
            (600u32, 400u32, normal),
            (240u32, 900u32, tall),
        ] {
            let ctx = egui::Context::default();
            let (mut app, _rt) = test_popup_with_error(&ctx);
            let rgba = vec![90u8; (w as usize) * (h as usize) * 4];
            let preview = build_quick_ask_preview(&ctx, w, h, &rgba);
            let tex_id = preview.texture.id();
            let mut state = QuickAskState::new(
                Some(AskAttachment::Image {
                    b64: Arc::new("AAAA".to_string()),
                    mime: "image/jpeg",
                    label: format!("Snip ({w}×{h})"),
                }),
                None,
            );
            state.pending_preview = Some(preview);
            app.content = PopupContent::QuickAsk(state);

            let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(QUICK_ASK_POPUP_WIDTH, 320.0));
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| render_popup(&mut app, ui, &ctx.clone()),
            );
            out.textures_delta.clear();

            let mut preview_rect: Option<Rect> = None;
            let mut max_shape_right = 0.0f32;
            for clipped in &out.shapes {
                let r = clipped.shape.visual_bounding_rect();
                max_shape_right = max_shape_right.max(r.right());
                if let egui::epaint::Shape::Mesh(mesh) = &clipped.shape
                    && mesh.texture_id == tex_id
                {
                    preview_rect = Some(r);
                }
            }

            let pr = preview_rect.expect("preview texture mesh must be painted");
            assert!(
                pr.width() <= QUICK_ASK_PREVIEW_MAX_W + 0.5
                    && pr.height() <= QUICK_ASK_PREVIEW_MAX_H + 0.5,
                "rendered preview ({w}x{h}) exceeded cap 180x64: got {:.1}x{:.1}",
                pr.width(),
                pr.height()
            );
            // inner = thumb_rect.shrink(1.0) so painted mesh is (expected - 2.0)
            assert!(
                (pr.width() - (expected.x - 2.0)).abs() <= 1.5
                    && (pr.height() - (expected.y - 2.0)).abs() <= 1.5,
                "rendered preview ({w}x{h}) expected ~{:.1}x{:.1}, got {:.1}x{:.1}",
                expected.x - 2.0,
                expected.y - 2.0,
                pr.width(),
                pr.height()
            );
            assert!(
                max_shape_right <= QUICK_ASK_POPUP_WIDTH + 1.0,
                "Quick Ask preview ({w}x{h}) must stay within QUICK_ASK_POPUP_WIDTH ({QUICK_ASK_POPUP_WIDTH}px), got {max_shape_right:.1}px"
            );
        }
    }

    #[test]
    fn quick_ask_preview_remove_button_clears_attachment_and_preview() {
        let ctx = egui::Context::default();
        let (mut app, _rt) = test_popup_with_error(&ctx);
        let rgba = vec![120u8; 600 * 400 * 4];
        let preview = build_quick_ask_preview(&ctx, 600, 400, &rgba);
        let mut state = QuickAskState::new(
            Some(AskAttachment::Image {
                b64: Arc::new("AAAA".to_string()),
                mime: "image/jpeg",
                label: "Snip (600×400)".to_string(),
            }),
            None,
        );
        state.pending_preview = Some(preview);
        app.content = PopupContent::QuickAsk(state);

        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(QUICK_ASK_POPUP_WIDTH, 300.0));
        run_frame(
            &ctx,
            &mut app,
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
        );

        // Preview card starts at y = HEADER_HEIGHT (52), inner_margin (10, 8), thumb height 64 ->
        // centered vertically around y = 52 + 8 + 32 = 92; right-aligned 24x24 button at
        // x = QUICK_ASK_POPUP_WIDTH - 16 (body right) - 10 (card right) - 12 (half btn) = 422.
        let remove_pos = Pos2::new(QUICK_ASK_POPUP_WIDTH - 16.0 - 10.0 - 12.0, HEADER_HEIGHT + 8.0 + 32.0);
        let mut down = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        down.events.push(egui::Event::PointerMoved(remove_pos));
        down.events.push(egui::Event::PointerButton {
            pos: remove_pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        run_frame(&ctx, &mut app, down);

        let mut up = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        up.events.push(egui::Event::PointerMoved(remove_pos));
        up.events.push(egui::Event::PointerButton {
            pos: remove_pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        run_frame(&ctx, &mut app, up);

        match &app.content {
            PopupContent::QuickAsk(state) => {
                assert!(
                    state.pending_attachment.is_none(),
                    "Clicking × on preview card must clear pending_attachment"
                );
                assert!(
                    state.pending_preview.is_none(),
                    "Clicking × on preview card must clear pending_preview"
                );
            }
            _ => panic!("expected QuickAsk content"),
        }
    }

    #[test]
    fn quick_ask_initial_composer_is_two_rows_tall_and_fits_width() {
        let ctx = egui::Context::default();
        let (mut app, _rt) = test_popup_with_error(&ctx);
        app.content = PopupContent::QuickAsk(QuickAskState::new(None, None));
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(QUICK_ASK_POPUP_WIDTH, 260.0));

        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| render_popup(&mut app, ui, &ctx.clone()),
        );
        out.textures_delta.clear();

        let max_shape_right = out
            .shapes
            .iter()
            .map(|s| s.shape.visual_bounding_rect().right())
            .fold(0.0f32, f32::max);
        assert!(
            max_shape_right <= QUICK_ASK_POPUP_WIDTH + 1.0,
            "Initial Quick Ask composer must stay within QUICK_ASK_POPUP_WIDTH ({QUICK_ASK_POPUP_WIDTH}px), got {max_shape_right:.1}px"
        );

        // Composer card is the BG_CARD rounded rect below the chip row (y > HEADER_HEIGHT + 24)
        let composer_rect = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Rect(r) if r.fill == theme::BG_CARD && r.rect.top() > HEADER_HEIGHT + 20.0 => {
                    Some(r.rect)
                }
                _ => None,
            })
            .max_by(|a, b| a.width().total_cmp(&b.width()))
            .expect("composer frame rect must be painted");

        assert!(
            composer_rect.height() >= 44.0,
            "Initial 2-row Quick Ask composer frame must be >= 44px tall, got {:.1}px",
            composer_rect.height()
        );
    }

    #[test]
    fn quick_ask_multiturn_thread_with_preview_and_composer_stays_within_bounds() {
        use crate::providers::AskTurn;

        let ctx = egui::Context::default();
        let (mut app, _rt) = test_popup_with_error(&ctx);
        let rgba = vec![80u8; 600 * 400 * 4];
        let preview = build_quick_ask_preview(&ctx, 600, 400, &rgba);
        let mut state = QuickAskState::new(
            Some(AskAttachment::Image {
                b64: Arc::new("AAAA".to_string()),
                mime: "image/jpeg",
                label: "Clipboard (600×400)".to_string(),
            }),
            None,
        );
        state.pending_preview = Some(preview);
        for idx in 0..4 {
            state.turns.push(AskTurn {
                role: AskRole::User,
                text: format!("Question #{idx}: inspect this layout and verify wrapping at 460px."),
                attachment: None,
            });
            state.turns.push(AskTurn {
                role: AskRole::Assistant,
                text: format!(
                    "**Answer #{idx}**: Multi-turn response with `inline_code` and a bullet list.\n\
                     - Ensures `ScrollArea` clamps the thread height cleanly.\n\
                     - Keeps the preview card and 2-row composer visible without clipping."
                ),
                attachment: None,
            });
        }
        app.content = PopupContent::QuickAsk(state);

        let screen = Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(QUICK_ASK_POPUP_WIDTH, QUICK_ASK_HEIGHT_MAX),
        );
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| render_popup(&mut app, ui, &ctx.clone()),
        );
        out.textures_delta.clear();

        let max_shape_right = out
            .shapes
            .iter()
            .filter_map(|s| {
                let vis = s.shape.visual_bounding_rect().intersect(s.clip_rect);
                vis.is_positive().then_some(vis.right())
            })
            .fold(0.0f32, f32::max);
        let max_shape_bottom = out
            .shapes
            .iter()
            .filter_map(|s| {
                let vis = s.shape.visual_bounding_rect().intersect(s.clip_rect);
                vis.is_positive().then_some(vis.bottom())
            })
            .fold(0.0f32, f32::max);
        let composer_bottom = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Rect(r) if r.fill == theme::BG_CARD => Some(r.rect.bottom()),
                _ => None,
            })
            .fold(0.0f32, f32::max);
        assert!(
            max_shape_right <= QUICK_ASK_POPUP_WIDTH + 1.0,
            "Multi-turn Quick Ask + preview must stay within {QUICK_ASK_POPUP_WIDTH}px width, got {max_shape_right:.1}px"
        );
        assert!(
            max_shape_bottom <= QUICK_ASK_HEIGHT_MAX + 1.0,
            "Multi-turn Quick Ask + preview must stay within {QUICK_ASK_HEIGHT_MAX}px height, got {max_shape_bottom:.1}px"
        );
        assert!(
            composer_bottom <= QUICK_ASK_HEIGHT_MAX,
            "Composer bottom must stay visible inside {QUICK_ASK_HEIGHT_MAX}px, got {composer_bottom:.1}px"
        );
        assert!(
            app.current_height <= QUICK_ASK_HEIGHT_MAX,
            "Synced Quick Ask height must not exceed {QUICK_ASK_HEIGHT_MAX}px, got {:.1}px",
            app.current_height
        );
    }
}
