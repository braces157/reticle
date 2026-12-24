use super::widgets;
use super::*;

pub(super) const QUICK_ASK_PREVIEW_MAX_W: f32 = 180.0;
pub(super) const QUICK_ASK_PREVIEW_MAX_H: f32 = 64.0;

const QUICK_ASK_STARTER_PROMPTS: &[&str] = &["What is this?", "Summarize key details"];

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
        "Selection"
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
        .unwrap_or_else(|| Vec2::new(56.0, 36.0));
    let row_h = thumb_size.y.max(36.0);
    Frame::new()
        .fill(theme::BG_CARD)
        .stroke(Stroke::new(1.0, widgets::WELL_BORDER))
        .corner_radius(CornerRadius::same(widgets::RADIUS_COMPOSER))
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            let inner_w = (body_w - 14.0).max(80.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.allocate_ui_with_layout(
                Vec2::new(inner_w, row_h),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;

                    paint_preview(ui, thumb_size, preview);
                    let title = quick_ask_preview_title(raw_label);
                    let dims_text = preview
                        .map(|p| format!("{} × {} px", p.dims.0, p.dims.1))
                        .unwrap_or_else(|| raw_label.to_string());
                    let info_width = (ui.available_width() - 40.).max(1.);
                    let (info, _) =
                        ui.allocate_exact_size(Vec2::new(info_width, row_h), Sense::hover());
                    let p = ui.painter();
                    p.text(
                        info.left_center() - Vec2::new(0., 1.),
                        egui::Align2::LEFT_BOTTOM,
                        title,
                        FontId::proportional(13.),
                        theme::TEXT_PRIMARY,
                    );
                    p.text(
                        info.left_center() + Vec2::new(0., 1.),
                        egui::Align2::LEFT_TOP,
                        dims_text,
                        FontId::proportional(12.),
                        widgets::META_TEXT,
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::header_icon_btn(ui, false, paint_close_icon)
                            .on_hover_text("Remove image")
                            .clicked()
                        {
                            removed = true;
                        }
                    });
                },
            );
        });
    removed
}

fn paint_preview(ui: &mut egui::Ui, thumb_size: Vec2, preview: Option<&QuickAskPreview>) {
    let (thumb_rect, _) = ui.allocate_exact_size(thumb_size, Sense::hover());
    let p = ui.painter();
    let r = CornerRadius::same(5);
    p.rect_filled(thumb_rect, r, theme::BG_WINDOW);
    if let Some(prev) = preview {
        egui::Image::new(&prev.texture)
            .corner_radius(r)
            .paint_at(ui, thumb_rect);
    } else {
        let bar = Color32::from_rgb(58, 61, 77);
        for (y, width, color) in [
            (9.0, 24.0, bar),
            (17.0, 34.0, bar),
            (25.0, 18.0, Color32::from_rgb(45, 79, 122)),
        ] {
            p.rect_filled(
                Rect::from_min_size(thumb_rect.min + Vec2::new(8.0, y), Vec2::new(width, 4.0)),
                CornerRadius::same(2),
                color,
            );
        }
    }
    p.rect_stroke(
        thumb_rect,
        r,
        Stroke::new(1.0, widgets::WELL_BORDER),
        StrokeKind::Inside,
    );
}

#[derive(Default)]
struct AskActions {
    stop: bool,
    clipboard: bool,
    last_snip: bool,
    remove: bool,
    copy: bool,
    prompt: Option<&'static str>,
}

pub(super) fn render_quick_ask_body(
    app: &mut SnipPopupApp,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
) -> Option<f32> {
    let body_w = ui.available_width().max(120.0);
    let has_last_crop = app.last_crop.is_some();
    let has_byok_key = app.config.has_byok_key();
    let fallback_provider = config_provider_meta(&app.config);
    let just_copied = app.just_copied();

    let escape_pressed = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let mut actions = AskActions::default();
    let mut open_config = false;
    let PopupContent::QuickAsk(state) = &mut app.content else {
        return None;
    };
    let input_id = ui.make_persistent_id("quick_ask_prompt_input");
    let input_focused = ui.memory(|m| m.has_focus(input_id));

    let mut submit_prompt = input_focused && consume_enter(ui);
    let has_image_preview = matches!(state.pending_attachment, Some(AskAttachment::Image { .. }));
    let has_attachment = state.pending_attachment.is_some();
    let has_answer = state.latest_assistant_text().is_some();
    let show_starters =
        has_attachment && has_byok_key && !state.is_streaming && state.turns.is_empty();
    let show_status_chip = state.is_streaming || has_answer;
    let show_dock_row = show_starters || show_status_chip;
    let has_error = state.error.is_some();

    let provider_meta = state
        .provider_label
        .as_deref()
        .map(provider_meta_label)
        .unwrap_or(fallback_provider);

    let outer = ui.vertical(|ui| {
        ui.set_max_width(body_w);

        // Attachment bar or preview card
        if let Some(AskAttachment::Image { label, .. }) = &state.pending_attachment {
            let label = label.clone();
            if render_quick_ask_image_preview(ui, body_w, &label, state.pending_preview.as_ref()) {
                actions.remove = true;
            }
            ui.add_space(12.0);
        } else if let Some(att) = &state.pending_attachment {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let chip_text = format!("{}  ×", att.label());
                actions.remove = widgets::prompt_chip_btn(ui, &chip_text, true)
                    .on_hover_text("Remove attached context")
                    .clicked();
            });
            ui.add_space(12.0);
        } else {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let tip = if has_last_crop {
                    "Attach your most recent selection"
                } else {
                    "No recent snip yet"
                };
                if widgets::action_btn(
                    ui,
                    "Attach selection",
                    false,
                    has_last_crop,
                    Some(paint_area_icon),
                )
                .on_hover_text(tip)
                .clicked()
                {
                    actions.last_snip = true;
                }
                if widgets::action_btn(ui, "Clipboard", false, true, None)
                    .on_hover_text("Attach text or image from clipboard")
                    .clicked()
                {
                    actions.clipboard = true;
                }
            });
            ui.add_space(12.0);
        }

        // Scrollable conversation thread
        if !state.turns.is_empty() || state.is_streaming {
            let preview_reserve = if has_image_preview { 88.0 } else { 42.0 };
            let dock_row_reserve = if show_dock_row { 37.0 } else { 0.0 };
            let err_reserve = if has_error { 56.0 } else { 0.0 };
            let composer_hint_reserve = 94.0;
            let max_thread_h = (QUICK_ASK_HEIGHT_MAX
                - HEADER_HEIGHT
                - 32.0 // body top + dock bottom padding
                - 12.0 // gap before dock
                - preview_reserve
                - dock_row_reserve
                - err_reserve
                - composer_hint_reserve
                - 6.0)
                .max(120.0);
            render_thread(ui, state, body_w, max_thread_h);
            ui.add_space(12.0);
        }

        if let Some(err) = &state.error {
            open_config = render_ask_error(ui, err, body_w);
            ui.add_space(10.0);
        }

        // Dock: starter prompts / streaming controls + composer + metadata hint row
        if show_dock_row {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                if show_starters {
                    for &prompt in QUICK_ASK_STARTER_PROMPTS {
                        if widgets::prompt_chip_btn(ui, prompt, false).clicked() {
                            actions.prompt = Some(prompt);
                        }
                    }
                }
                if state.is_streaming {
                    if widgets::prompt_chip_btn(ui, "Stop", true)
                        .on_hover_text("Stop streaming (Esc)")
                        .clicked()
                    {
                        actions.stop = true;
                    }
                } else if has_answer {
                    let label = if just_copied { "Copied" } else { "Copy" };
                    if widgets::prompt_chip_btn(ui, label, just_copied)
                        .on_hover_text("Copy latest answer (Ctrl+C)")
                        .clicked()
                    {
                        actions.copy = true;
                    }
                }
            });
            ui.add_space(10.0);
        }

        let placeholder = if !state.turns.is_empty() {
            "Ask a follow-up"
        } else if has_image_preview {
            "Ask about this capture"
        } else {
            "Ask anything…"
        };
        submit_prompt |= render_composer(ui, state, body_w, input_id, input_focused, placeholder);

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            widgets::meta_label(ui, &provider_meta, (body_w - 110.0).max(80.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let hint = if state.is_streaming {
                    "Esc to stop"
                } else {
                    "Enter to send"
                };
                ui.label(RichText::new(hint).size(12.0).color(widgets::META_TEXT));
            });
        });
    });

    if actions.remove {
        state.pending_attachment = None;
        state.pending_preview = None;
        state.needs_input_focus = true;
    }
    if let Some(prompt) = actions.prompt {
        state.draft = prompt.to_string();
        submit_prompt = true;
    }
    if escape_pressed {
        app.handle_quick_ask_escape(ctx);
    } else if actions.stop {
        app.abort_active_ask();
    } else if submit_prompt {
        app.submit_quick_ask(ctx);
    }
    if actions.clipboard {
        app.attach_clipboard_to_quick_ask(ctx);
    } else if actions.last_snip {
        app.attach_last_snip_to_quick_ask(ctx);
    }
    if actions.copy {
        app.copy_primary_result(ctx);
    }
    if open_config {
        app.open_ai_settings(ctx);
    }

    Some(outer.response.rect.height())
}

fn consume_enter(ui: &mut egui::Ui) -> bool {
    ui.input_mut(|i| {
        let before = i.events.len();
        i.events.retain(|event| {
            !matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.matches_exact(egui::Modifiers::NONE)
            )
        });
        before != i.events.len()
    })
}

fn render_thread(ui: &mut egui::Ui, state: &mut QuickAskState, body_w: f32, max_thread_h: f32) {
    ScrollArea::vertical()
        .id_salt("quick_ask_thread_scroll")
        .max_height(max_thread_h)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_max_width(body_w);
            for (idx, turn) in state.turns.iter().enumerate() {
                if idx > 0 {
                    ui.add_space(12.0);
                }
                match turn.role {
                    AskRole::User => render_user_turn(ui, turn, body_w),
                    AskRole::Assistant => {
                        render_v2_markdown(ui, &turn.text);
                    }
                }
            }

            if state.is_streaming {
                if !state.turns.is_empty() {
                    ui.add_space(12.0);
                }
                if let Some(ref partial) = state.streaming_text
                    && !partial.is_empty()
                {
                    render_v2_markdown(ui, partial);
                } else {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 9.0;
                        widgets::paint_spinner(ui, 14.0);
                        ui.label(
                            RichText::new("Thinking…")
                                .size(13.0)
                                .color(theme::TEXT_TERTIARY),
                        );
                    });
                }
            }

            if state.needs_scroll_to_bottom {
                ui.scroll_to_cursor(Some(Align::BOTTOM));
                state.needs_scroll_to_bottom = false;
            }
        });
}

pub(super) fn render_user_turn(ui: &mut egui::Ui, turn: &crate::providers::AskTurn, body_w: f32) {
    let max_bubble_w = (body_w * 0.85).max(120.0);
    let inner_max_w = (max_bubble_w - 22.0).max(80.0);
    let mut job = LayoutJob::default();
    job.wrap.max_width = inner_max_w;
    if let Some(ref att) = turn.attachment {
        job.append(
            &format!("{}\n", att.label()),
            0.0,
            TextFormat {
                font_id: FontId::proportional(11.0),
                color: theme::TEXT_TERTIARY,
                line_height: Some(16.0),
                ..Default::default()
            },
        );
    }
    job.append(
        &turn.text,
        0.0,
        TextFormat {
            font_id: FontId::proportional(13.0),
            color: theme::TEXT_PRIMARY,
            line_height: Some(19.0),
            ..Default::default()
        },
    );
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let bubble_w = (galley.size().x + 22.0).min(max_bubble_w);

    ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
        Frame::new()
            .fill(widgets::USER_BUBBLE_BG)
            .corner_radius(CornerRadius {
                nw: 10,
                ne: 10,
                se: 3,
                sw: 10,
            })
            .inner_margin(Margin::symmetric(11, 7))
            .show(ui, |ui| {
                ui.set_max_width((bubble_w - 22.0).max(40.0));
                ui.add(egui::Label::new(galley).selectable(true));
            });
    });
}

fn render_ask_error(ui: &mut egui::Ui, err: &str, body_w: f32) -> bool {
    let mut open_config = false;
    Frame::new()
        .fill(theme::WARN_BANNER_BG)
        .stroke(Stroke::new(1.0, theme::WARN_BANNER_BORDER))
        .corner_radius(CornerRadius::same(widgets::RADIUS_PANEL_BTN))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            let inner_w = (body_w - 26.0).max(80.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.add(
                egui::Label::new(RichText::new(err).size(12.0).color(theme::WARN_BANNER_TEXT))
                    .wrap(),
            );
            if needs_config(err) {
                ui.add_space(6.0);
                if widgets::prompt_chip_btn(ui, "AI settings", true).clicked() {
                    open_config = true;
                }
            }
        });
    open_config
}

fn render_composer(
    ui: &mut egui::Ui,
    state: &mut QuickAskState,
    body_w: f32,
    input_id: egui::Id,
    input_focused: bool,
    placeholder: &str,
) -> bool {
    let mut submit_prompt = false;
    let composer_stroke = if input_focused {
        Stroke::new(1.0, widgets::COMPOSER_BORDER_FOCUS)
    } else {
        Stroke::new(1.0, widgets::COMPOSER_BORDER)
    };
    Frame::new()
        .fill(theme::BG_CARD)
        .stroke(composer_stroke)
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
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let edit_w = (inner_w - 36.0).max(80.0);
                let edit_box = ui.allocate_ui_with_layout(
                    Vec2::new(edit_w, 0.0),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.set_max_width(edit_w);
                        let pad = if state.draft.contains('\n') {
                            0.
                        } else {
                            ui.text_style_height(&egui::TextStyle::Body) * 0.5
                        };
                        ui.add_space(pad);
                        render_input(ui, state, edit_w, input_id, placeholder);
                        ui.add_space(pad);
                    },
                );

                let can_send = !state.draft.trim().is_empty();
                let top_pad = ((edit_box.response.rect.height() - 28.0) * 0.5).max(0.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if top_pad > 0.0 {
                        ui.add_space(top_pad);
                    }
                    if widgets::send_icon_btn(
                        ui,
                        can_send,
                        "Send (Enter · Shift+Enter for newline)",
                    )
                    .clicked()
                        && can_send
                    {
                        submit_prompt = true;
                    }
                });
            });
        });

    submit_prompt
}

fn render_input(
    ui: &mut egui::Ui,
    state: &mut QuickAskState,
    edit_w: f32,
    input_id: egui::Id,
    placeholder: &str,
) {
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
                    .font(FontId::proportional(13.0))
                    .text_color(theme::TEXT_PRIMARY)
                    .hint_text(
                        RichText::new(placeholder)
                            .size(13.0)
                            .color(theme::TEXT_MUTED),
                    )
                    .desired_rows(1)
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
}
