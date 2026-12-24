mod markdown;
mod quick_ask;
#[cfg(test)]
mod tests;
mod toast;
mod widgets;

use crate::config::{AiProviderKind, AppConfig};
use crate::ocr_format::SmartFormatKind;
use crate::providers::{AskAttachment, AskRole, SnipAction, SnipOutput};
use crate::snip::toolbar::{
    paint_area_icon, paint_close_icon, paint_copy_icon, paint_download_icon, paint_pin_icon,
    paint_play_icon,
};
use crate::ui::ocr_highlight;
use crate::ui::popup::{
    POPUP_HEIGHT_MAX_RESULT, PopupContent, QUICK_ASK_HEIGHT_MAX, QuickAskPreview, QuickAskState,
    SnipPopupApp, ToastKind,
};
use crate::ui::theme;
use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Panel, Pos2, Rect,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, Vec2, ViewportCommand,
};
use markdown::{detect_code_language, render_v2_markdown};
use quick_ask::render_quick_ask_body;
use std::borrow::Cow;
use toast::render_v2_toast;

const HEADER_HEIGHT: f32 = 44.0;
const FOOTER_HEIGHT: f32 = 55.0;

const EXPLAIN_FOLLOWUP_CHIPS: &[&str] = &["Any edge cases?", "Simplify this"];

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

pub(super) fn language_picker(ui: &mut egui::Ui, code: &str) -> Option<&'static str> {
    widgets::lang_chip_dropdown(
        ui,
        "translate_lang_chip",
        None,
        code,
        QUICK_LANGUAGES,
        &language_display_name(code),
    )
}

fn language_display_name(code: &str) -> Cow<'static, str> {
    let trimmed = code.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return Cow::Borrowed("Auto");
    }
    for &(c, name) in QUICK_LANGUAGES {
        if c.eq_ignore_ascii_case(trimmed) {
            return Cow::Borrowed(name);
        }
    }
    if trimmed.eq_ignore_ascii_case("zh") {
        return Cow::Borrowed("Chinese");
    }
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => Cow::Owned(format!("{}{}", first.to_uppercase(), chars.as_str())),
        None => Cow::Borrowed("Auto"),
    }
}

fn provider_meta_label(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((_, right)) = trimmed.rsplit_once(" · ") {
        let r = right.trim();
        if !r.is_empty() {
            return r.to_owned();
        }
    }
    if let Some((vendor, rest)) = trimmed.split_once(" (")
        && let Some(model) = rest.strip_suffix(')')
    {
        let model = model.trim();
        let short_model = model.rsplit('/').next().unwrap_or(model).trim();
        if !short_model.is_empty() {
            return format!("{} · {short_model}", vendor.trim());
        }
    }
    trimmed.to_owned()
}

fn config_provider_meta(config: &AppConfig) -> String {
    let vendor = match config.ai_provider.provider {
        AiProviderKind::Gemini => "Gemini",
        AiProviderKind::OpenAi => "OpenAI",
    };
    let model = config.ai_provider.effective_model().trim();
    let short_model = model.rsplit('/').next().unwrap_or(model).trim();
    if short_model.is_empty() {
        vendor.to_owned()
    } else {
        format!("{vendor} · {short_model}")
    }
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
            ui.spacing_mut().item_spacing.y = 0.0;
            render_header(app, ui, ctx);
            if app.content.is_streaming() {
                render_loading_shimmer(ui);
            } else {
                widgets::draw_divider(ui, widgets::DIVIDER);
            }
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
                widgets::draw_divider(ui, widgets::DIVIDER);
                render_footer(app, ui, ctx);
            });
    }

    let mut measured_body_h: Option<f32> = None;
    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(theme::BG_WINDOW))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            measured_body_h = render_body(app, ui, ctx);
        });

    if let Some(inner_h) = measured_body_h {
        let chrome_h = HEADER_HEIGHT + 32.0 + if show_footer { FOOTER_HEIGHT } else { 0.0 } + 2.0;
        app.sync_measured_height(ctx, chrome_h + inner_h);
    }
}

fn render_loading_shimmer(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.5), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, widgets::DIVIDER);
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
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
    let tex = crate::ui::brand::header_mark_texture(ui.ctx());
    ui.painter().image(
        tex.id(),
        rect,
        egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn header_title_and_meta(app: &SnipPopupApp) -> (&'static str, Option<Cow<'static, str>>) {
    match &app.content {
        PopupContent::Ocr {
            text,
            ai_enhancing,
            local_ocr_pending,
            is_formatted_view,
            format_badge,
            ..
        } => {
            let meta = if (*ai_enhancing || *local_ocr_pending) && text.trim().is_empty() {
                Some(Cow::Borrowed("Reading…"))
            } else if !*is_formatted_view && *format_badge != Some("1 Line") {
                Some(Cow::Borrowed("Raw OCR"))
            } else {
                let lines = text.lines().count().max(1);
                if lines == 1 {
                    Some(Cow::Borrowed("1 line"))
                } else {
                    Some(Cow::Owned(format!("{lines} lines")))
                }
            };
            ("Extracted text", meta)
        }
        PopupContent::Result { output, .. } => {
            let is_explain = app.active_action == SnipAction::ExplainCode || output.is_markdown;
            let title = if is_explain {
                "Explain"
            } else {
                match app.active_action {
                    SnipAction::Translate => "Translate",
                    SnipAction::ExplainCode => "Explain",
                    SnipAction::Ocr => "Extracted text",
                }
            };
            let meta = if is_explain {
                detect_code_language(&output.primary_text).map(|(lang, _)| Cow::Borrowed(lang))
            } else {
                None
            };
            (title, meta)
        }
        PopupContent::Loading { action } => {
            let title = match action {
                SnipAction::Translate => "Translate",
                SnipAction::ExplainCode => "Explain",
                SnipAction::Ocr => "Extracted text",
            };
            (title, None)
        }
        PopupContent::QuickAsk(_) => ("Ask", None),
        PopupContent::Error { .. } => ("Reticle", None),
        PopupContent::Hidden | PopupContent::Toast { .. } => ("Reticle", None),
    }
}

fn render_header(app: &mut SnipPopupApp, ui: &mut egui::Ui, ctx: &egui::Context) {
    let drag_rect = ui.max_rect();
    let drag_sense = ui.interact(drag_rect, ui.scope_id().with("header_drag"), Sense::drag());
    let (title, meta) = header_title_and_meta(app);

    let (header_row, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), HEADER_HEIGHT - 1.0),
        Sense::hover(),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(header_row)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            Frame::new()
                .inner_margin(Margin {
                    left: 16,
                    right: 10,
                    top: 0,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    ui.set_height(HEADER_HEIGHT - 1.0);
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        paint_reticle_mark(ui);

                        ui.label(
                            RichText::new(title)
                                .size(13.0)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                        if let Some(detail) = meta {
                            ui.label(
                                RichText::new(detail.into_owned())
                                    .size(12.0)
                                    .color(widgets::META_TEXT),
                            );
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            if widgets::header_icon_btn(ui, false, paint_close_icon)
                                .on_hover_text("Close (Esc)")
                                .clicked()
                            {
                                app.hide_popup(ctx);
                            }

                            if widgets::header_icon_btn(ui, app.pinned, paint_pin_icon)
                                .on_hover_text(if app.pinned {
                                    "Unpin window"
                                } else {
                                    "Keep on top"
                                })
                                .clicked()
                            {
                                app.pinned = !app.pinned;
                            }
                        });
                    });
                });
        },
    );

    if drag_sense.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

fn render_body(app: &mut SnipPopupApp, ui: &mut egui::Ui, ctx: &egui::Context) -> Option<f32> {
    Frame::new()
        .inner_margin(Margin::same(16))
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
        local_ocr_pending,
        user_edited,
        is_formatted_view,
        ..
    } = &mut app.content
    else {
        unreachable!()
    };
    let mut toggle_raw: Option<bool> = None;
    let mut join_ocr = false;
    let outer = ui.vertical(|ui| {
        let (sel_raw, clicked_join) = ocr_view_selector(
            ui,
            *format_kind,
            *format_badge,
            *ai_enhancing || *local_ocr_pending,
            *is_formatted_view,
        );
        toggle_raw = sel_raw;
        join_ocr = clicked_join;
        ui.add_space(12.0);
        if ocr_editor(ui, text, *format_kind, *is_formatted_view) {
            *user_edited = true;
            *format_badge = None;
        }
    });
    if join_ocr {
        app.apply_join_ocr(ctx);
    } else {
        match toggle_raw {
            Some(true) => app.reset_ocr_text(ctx),
            Some(false) => app.apply_smart_format_ocr(ctx),
            None => {}
        }
    }
    outer.response.rect.height()
}

fn ocr_view_selector(
    ui: &mut egui::Ui,
    active_kind: Option<SmartFormatKind>,
    format_badge: Option<&str>,
    ai_enhancing: bool,
    formatted_active: bool,
) -> (Option<bool>, bool) {
    let mut selected_raw = None;
    let mut join_clicked = false;
    let (badge_fill, badge_text_col, _) = if ai_enhancing {
        (
            theme::ACCENT_TINT,
            theme::ACCENT_INLINE_CODE,
            theme::ACCENT_PICK,
        )
    } else {
        ocr_highlight::format_badge_palette(active_kind)
    };
    let status_label = if ai_enhancing {
        "Reading…".to_string()
    } else if let Some(badge) = format_badge {
        if badge == "1 Line" {
            "1 line".to_string()
        } else {
            badge.to_string()
        }
    } else {
        active_kind
            .map(|k| k.label().to_string())
            .unwrap_or_else(|| "Text".to_string())
    };

    ui.horizontal(|ui| {
        ui.set_height(28.0);
        ui.spacing_mut().interact_size.y = 28.;
        let text_galley =
            ui.painter()
                .layout_no_wrap(status_label, FontId::proportional(12.0), badge_text_col);
        let pill_w = text_galley.size().x + 16.0;
        let (pill_rect, _) = ui.allocate_exact_size(Vec2::new(pill_w, 22.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(pill_rect, CornerRadius::same(6), badge_fill);
        p.galley(
            Pos2::new(
                pill_rect.left() + 8.0,
                pill_rect.center().y - text_galley.size().y * 0.5,
            ),
            text_galley,
            badge_text_col,
        );

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            selected_raw = widgets::segment_control(ui, "Raw", "Formatted", !formatted_active);
            if widgets::compact_ghost_btn(ui, "Join lines", Some(widgets::paint_join_lines_icon))
                .on_hover_text("Join all lines into one clean line")
                .clicked()
            {
                join_clicked = true;
            }
        });
    });

    (selected_raw, join_clicked)
}

fn ocr_editor(
    ui: &mut egui::Ui,
    text: &mut String,
    active_kind: Option<SmartFormatKind>,
    is_formatted_view: bool,
) -> bool {
    let mut changed = false;
    let editor_id = ui.scope_id().with("ocr_inline_editor");
    let is_focused = ui.memory(|m| m.has_focus(editor_id));
    let card_stroke = if is_focused {
        Stroke::new(1.0, widgets::COMPOSER_BORDER_FOCUS)
    } else {
        Stroke::new(1.0, widgets::WELL_BORDER)
    };
    let is_prose = matches!(
        active_kind,
        Some(SmartFormatKind::Prose | SmartFormatKind::Cjk)
    );
    let show_gutter = is_formatted_view && active_kind.is_some() && !is_prose;
    let margin = if show_gutter {
        Margin {
            left: 0,
            right: 12,
            top: 12,
            bottom: 12,
        }
    } else {
        Margin::symmetric(16, 12)
    };

    Frame::new()
        .fill(theme::BG_CARD)
        .stroke(card_stroke)
        .corner_radius(CornerRadius::same(widgets::RADIUS_PANEL_BTN))
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let max_scroll_h = (POPUP_HEIGHT_MAX_RESULT - 186.0).max(120.0);
            ScrollArea::vertical()
                .max_height(max_scroll_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let line_count = text.lines().count().max(1);
                    let card_inner_w = ui.available_width();
                    let edit_w = if show_gutter {
                        (card_inner_w - 36.0).max(80.0)
                    } else {
                        card_inner_w.max(80.0)
                    };
                    let mut layouter = |ui: &egui::Ui,
                                        string: &dyn egui::TextBuffer,
                                        wrap_width: f32| {
                        let max_w = wrap_width.min(edit_w);
                        let job = if !is_formatted_view {
                            let mut j = LayoutJob::default();
                            j.wrap.max_width = max_w;
                            j.append(
                                string.as_str(),
                                0.0,
                                TextFormat {
                                    font_id: FontId::monospace(12.0),
                                    color: widgets::RAW_TEXT,
                                    line_height: Some(20.0),
                                    ..Default::default()
                                },
                            );
                            j
                        } else if is_prose {
                            let mut j = LayoutJob::default();
                            j.wrap.max_width = max_w;
                            j.append(
                                string.as_str(),
                                0.0,
                                TextFormat {
                                    font_id: FontId::proportional(13.0),
                                    color: widgets::RAW_TEXT,
                                    line_height: Some(20.8),
                                    ..Default::default()
                                },
                            );
                            j
                        } else {
                            ocr_highlight::build_ocr_layout_job(string.as_str(), max_w, active_kind)
                        };
                        ui.fonts_mut(|f| f.layout_job(job))
                    };

                    if show_gutter {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            line_numbers(ui, line_count);
                            let edit = egui::TextEdit::multiline(text)
                                .id(editor_id)
                                .frame(Frame::NONE)
                                .desired_width(edit_w)
                                .desired_rows(line_count.clamp(3, 14))
                                .layouter(&mut layouter);
                            changed = ui.add(edit).changed();
                        });
                    } else {
                        let edit = egui::TextEdit::multiline(text)
                            .id(editor_id)
                            .frame(Frame::NONE)
                            .desired_width(edit_w)
                            .desired_rows(line_count.clamp(3, 14))
                            .layouter(&mut layouter);
                        changed = ui.add(edit).changed();
                    }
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
    let gutter_w = 36.0;
    let gutter_h = 20.0 * line_count as f32;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(gutter_w, gutter_h), Sense::hover());
    let job = LayoutJob::single_section(
        gutter,
        TextFormat {
            font_id: FontId::monospace(12.0),
            color: widgets::GUTTER_TEXT,
            line_height: Some(20.0),
            ..Default::default()
        },
    );
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    ui.painter().galley(
        Pos2::new(rect.right() - 14.0 - galley.size().x, rect.top()),
        galley,
        widgets::GUTTER_TEXT,
    );
}

fn render_loading(ui: &mut egui::Ui, action: SnipAction) -> f32 {
    let verb = match action {
        SnipAction::Translate => "Translating…",
        SnipAction::ExplainCode => "Explaining…",
        SnipAction::Ocr => "Reading text…",
    };
    let r = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 9.0;
        widgets::paint_spinner(ui, 14.0);
        ui.label(RichText::new(verb).size(13.5).color(theme::TEXT_TERTIARY));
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
    let needs_cfg = needs_config(title) || needs_config(message);
    let has_last_region = app.last_crop.is_some();
    let mut open_config_clicked = false;
    let mut retry_action = None;
    let mut dismiss_clicked = false;
    let r = ui.vertical(|ui| {
        Frame::new()
            .fill(theme::BG_CARD)
            .stroke(Stroke::new(1.0, widgets::WELL_BORDER))
            .corner_radius(CornerRadius::same(widgets::RADIUS_PANEL_BTN))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    widgets::paint_status_badge(ui);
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
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), 30.),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if needs_cfg {
                    if widgets::action_btn(ui, "Add key", true, true, None).clicked() {
                        open_config_clicked = true;
                    }
                    if has_last_region
                        && widgets::action_btn(ui, "Translate instead", false, true, None).clicked()
                    {
                        retry_action = Some(SnipAction::Translate);
                    }
                } else if has_last_region
                    && widgets::action_btn(ui, "Retry", true, true, None).clicked()
                {
                    retry_action = Some(app.active_action);
                }

                if !has_last_region && !needs_cfg {
                    dismiss_clicked =
                        widgets::action_btn(ui, "Dismiss", false, true, None).clicked();
                }
            },
        );
    });
    if open_config_clicked {
        app.open_ai_settings(ctx);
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
    let PopupContent::Result {
        output,
        is_streaming,
    } = &app.content
    else {
        unreachable!()
    };
    let is_explain = app.active_action == SnipAction::ExplainCode || output.is_markdown;
    let current_tl = app.config.normalized_target_language();
    let has_byok_key = app.config.has_byok_key();
    let body_w = ui.available_width().max(120.0);

    let mut chosen_lang = None;
    let mut swap = false;
    let mut submit_followup = false;
    let mut retry_question = None;
    let mut clicked_chip: Option<&'static str> = None;

    let total_h = if is_explain {
        let prompts = || {
            EXPLAIN_FOLLOWUP_CHIPS.iter().copied().filter(|prompt| {
                !app.explain_history
                    .iter()
                    .any(|t| t.role == AskRole::User && t.text == *prompt)
            })
        };
        let show_chips = !*is_streaming
            && !output.primary_text.is_empty()
            && has_byok_key
            && prompts().next().is_some();
        let dock_h = if show_chips {
            27.0 + 10.0 + 40.0 + 12.0
        } else {
            40.0 + 12.0
        };
        let max_scroll_h =
            (POPUP_HEIGHT_MAX_RESULT - HEADER_HEIGHT - FOOTER_HEIGHT - 32.0 - dock_h).max(120.0);
        let outer = ui.vertical(|ui| {
            ui.set_max_width(body_w);
            ScrollArea::vertical()
                .id_salt("explain_body_scroll")
                .stick_to_bottom(!app.explain_history.is_empty())
                .max_height(max_scroll_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_max_width(body_w);
                    chosen_lang = result_languages(ui, output, true, &current_tl, false, &mut swap);
                    ui.add_space(12.0);
                    for turn in &app.explain_history {
                        match turn.role {
                            AskRole::User => quick_ask::render_user_turn(ui, turn, body_w),
                            AskRole::Assistant => render_v2_markdown(ui, &turn.text),
                        }
                        ui.add_space(12.);
                    }
                    if *is_streaming && output.primary_text.is_empty() {
                        ui.horizontal(|ui| {
                            widgets::paint_spinner(ui, 14.);
                            ui.label("Thinking…");
                        });
                    } else {
                        render_output(ui, output, true);
                        if !*is_streaming
                            && output.primary_text.is_empty()
                            && output.warning.is_some()
                            && let Some(question) = app
                                .explain_history
                                .last()
                                .filter(|turn| turn.role == AskRole::User)
                            && widgets::action_btn(ui, "Retry follow-up", false, true, None)
                                .clicked()
                        {
                            retry_question = Some(question.text.clone());
                        }
                    }
                });

            ui.add_space(12.0);
            if show_chips {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    for prompt in prompts() {
                        if widgets::prompt_chip_btn(ui, prompt, false).clicked() {
                            clicked_chip = Some(prompt);
                        }
                    }
                });
                ui.add_space(10.0);
            }
            if render_followup_input(ui, &mut app.followup_input, body_w) {
                submit_followup = true;
            }
        });
        outer.response.rect.height()
    } else {
        let max_scroll_h =
            (POPUP_HEIGHT_MAX_RESULT - HEADER_HEIGHT - FOOTER_HEIGHT - 32.0).max(120.0);
        let outer = ui.vertical(|ui| {
            ui.set_max_width(body_w);
            ScrollArea::vertical()
                .id_salt("translate_body_scroll")
                .max_height(max_scroll_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_max_width(body_w);
                    chosen_lang = result_languages(
                        ui,
                        output,
                        false,
                        &current_tl,
                        app.translation_swapped,
                        &mut swap,
                    );
                    ui.add_space(16.0);
                    render_output(ui, output, false);
                });
        });
        outer.response.rect.height()
    };

    if swap {
        app.swap_translation();
    }
    if let Some(lang) = chosen_lang {
        app.change_target_language(ctx, lang);
    }
    if let Some(prompt) = clicked_chip {
        app.followup_input = prompt.to_string();
        submit_followup = true;
    }
    if let Some(question) = retry_question {
        let draft = std::mem::replace(&mut app.followup_input, question);
        app.submit_explain_followup(ctx);
        app.followup_input = draft;
    } else if submit_followup {
        app.submit_explain_followup(ctx);
    }

    total_h
}

fn result_languages(
    ui: &mut egui::Ui,
    output: &SnipOutput,
    is_explain: bool,
    current_tl: &str,
    swapped: bool,
    swap: &mut bool,
) -> Option<&'static str> {
    let display_tl = language_display_name(current_tl);
    ui.horizontal(|ui| {
        ui.set_height(26.0);
        ui.spacing_mut().item_spacing.x = 6.0;
        if is_explain {
            if let Some((lang_name, lang_col)) = detect_code_language(&output.primary_text) {
                widgets::static_lang_chip(ui, lang_name, Some(lang_col));
            }
            widgets::lang_chip_dropdown(
                ui,
                "explain_lang_chip",
                Some("Answer in "),
                current_tl,
                QUICK_LANGUAGES,
                &display_tl,
            )
        } else {
            let src_name =
                language_display_name(output.detected_language.as_deref().unwrap_or("auto"));
            let target = |ui: &mut egui::Ui| language_picker(ui, current_tl);
            let mut chosen = None;
            if swapped {
                chosen = target(ui);
            } else {
                widgets::static_lang_chip(ui, &src_name, None);
            }
            if output
                .original_text
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
                && !output.primary_text.is_empty()
            {
                *swap = widgets::header_icon_btn(ui, false, widgets::paint_swap)
                    .on_hover_text("Swap languages")
                    .clicked();
            } else {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.), Sense::hover());
                widgets::paint_right_arrow(ui.painter(), rect.center(), theme::TEXT_MUTED);
            }
            if swapped {
                widgets::static_lang_chip(ui, &src_name, None);
            } else {
                chosen = target(ui);
            }
            chosen
        }
    })
    .inner
}

fn render_output(ui: &mut egui::Ui, output: &SnipOutput, is_explain: bool) {
    if let Some(ref warning) = output.warning {
        widgets::warning_banner(ui, warning);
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
                16.0,
                widgets::TRANSLATION_TEXT,
                24.0,
            );
        }
    }

    if (!is_explain || output.primary_text.is_empty())
        && let Some(ref raw_ocr) = output.original_text
        && !raw_ocr.trim().is_empty()
    {
        if !output.primary_text.is_empty() {
            ui.add_space(16.0);
            widgets::draw_divider(ui, widgets::DIVIDER);
            ui.add_space(16.0);
            wrapped_text(
                ui,
                raw_ocr.trim(),
                ui.available_width(),
                13.0,
                theme::TEXT_TERTIARY,
                20.15,
            );
        } else {
            Frame::new()
                .fill(theme::BG_CARD)
                .stroke(Stroke::new(1.0, widgets::WELL_BORDER))
                .corner_radius(CornerRadius::same(widgets::RADIUS_PANEL_BTN))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    wrapped_text(
                        ui,
                        raw_ocr.trim(),
                        ui.available_width(),
                        13.0,
                        theme::TEXT_TERTIARY,
                        20.0,
                    );
                });
        }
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

fn render_followup_input(ui: &mut egui::Ui, text: &mut String, body_w: f32) -> bool {
    let mut submitted = false;
    let input_id = ui.scope_id().with("explain_followup_input");
    let focused = ui.memory(|m| m.has_focus(input_id));
    let stroke = if focused {
        Stroke::new(1.0, widgets::COMPOSER_BORDER_FOCUS)
    } else {
        Stroke::new(1.0, widgets::COMPOSER_BORDER)
    };
    Frame::new()
        .fill(theme::BG_CARD)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(widgets::RADIUS_COMPOSER))
        .inner_margin(Margin {
            left: 12,
            right: 5,
            top: 5,
            bottom: 5,
        })
        .show(ui, |ui| {
            let inner_w = (body_w - 19.0).max(80.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.set_height(28.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let edit_w = (inner_w - 36.0).max(80.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(text)
                        .id(input_id)
                        .frame(Frame::NONE)
                        .font(FontId::proportional(13.0))
                        .text_color(theme::TEXT_PRIMARY)
                        .hint_text(
                            RichText::new("Ask a follow-up")
                                .size(13.0)
                                .color(theme::TEXT_MUTED),
                        )
                        .desired_width(edit_w),
                );
                let can_send = !text.trim().is_empty();
                if can_send && resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submitted = true;
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::send_icon_btn(ui, can_send, "Send (Enter)").clicked() && can_send {
                        submitted = true;
                    }
                });
            });
        });
    submitted
}

fn render_footer(app: &mut SnipPopupApp, ui: &mut egui::Ui, ctx: &egui::Context) {
    let streaming = app.content.is_streaming();
    let source_meta = match &app.content {
        PopupContent::Ocr { format_badge, .. } => {
            if streaming {
                None
            } else if *format_badge == Some("AI OCR") {
                Some(config_provider_meta(&app.config))
            } else {
                Some("Read on this PC".to_owned())
            }
        }
        PopupContent::Result {
            output,
            is_streaming: false,
        } => Some(provider_meta_label(&output.provider_label)),
        _ => None,
    };

    Frame::new()
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_height(30.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if app.just_copied() {
                    widgets::copied_status_pill(ui);
                } else if widgets::action_btn(ui, "Copy", true, true, Some(paint_copy_icon))
                    .on_hover_text("Copy to clipboard (Ctrl+C)")
                    .clicked()
                {
                    app.copy_primary_result(ctx);
                }

                if widgets::action_btn(ui, "New snip", false, true, Some(paint_area_icon))
                    .on_hover_text("Capture a new region")
                    .clicked()
                {
                    app.trigger_snip_overlay(ctx);
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if streaming {
                        ui.label(
                            RichText::new("Streaming…")
                                .size(12.0)
                                .color(widgets::META_TEXT),
                        );
                        widgets::paint_spinner(ui, 12.0);
                    } else if let Some(tag) = source_meta {
                        widgets::meta_label(ui, &tag, ui.available_width().max(40.0));
                    }
                });
            });
        });
}
