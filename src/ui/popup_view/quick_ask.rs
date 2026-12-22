use super::*;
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
        Pos2::new(rect.left() + 8.0, rect.center().y - galley.size().y * 0.5),
        galley,
        ink,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

pub(super) const QUICK_ASK_PREVIEW_MAX_W: f32 = 180.0;
pub(super) const QUICK_ASK_PREVIEW_MAX_H: f32 = 64.0;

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
                        ui.label(RichText::new(dims_text).size(11.5).color(theme::TEXT_MUTED));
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

#[derive(Default)]
struct AskActions {
    stop: bool,
    clipboard: bool,
    last_snip: bool,
    remove: bool,
    copy: bool,
}

pub(super) fn render_quick_ask_body(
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

    let escape_pressed = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let mut actions = AskActions::default();
    let mut open_config = false;
    let PopupContent::QuickAsk(state) = &mut app.content else {
        return None;
    };
    let input_id = ui.make_persistent_id("quick_ask_prompt_input");
    let input_focused = ui.memory(|m| m.has_focus(input_id));

    let mut submit_prompt = input_focused && consume_enter(ui);
    let outer = ui.vertical(|ui| {
        ui.set_max_width(body_w);
        let has_image_preview =
            matches!(state.pending_attachment, Some(AskAttachment::Image { .. }));
        if !state.turns.is_empty() || state.is_streaming {
            render_thread(ui, state, body_w, has_image_preview);
        }
        if let Some(err) = &state.error {
            open_config = render_ask_error(ui, err, body_w);
        }
        actions = render_context_controls(ui, state, body_w, has_last_crop, just_copied);
        submit_prompt |= render_composer(ui, state, body_w, input_id, input_focused);
    });
    if actions.remove {
        state.pending_attachment = None;
        state.pending_preview = None;
        state.needs_input_focus = true;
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
        app.open_config();
    }

    Some(outer.response.rect.height())
}

fn consume_enter(ui: &mut egui::Ui) -> bool {
    ui.input_mut(|i| {
        let before = i.events.len();
        i.events.retain(|event| {
            !matches!(event,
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

fn render_thread(
    ui: &mut egui::Ui,
    state: &mut QuickAskState,
    body_w: f32,
    has_image_preview: bool,
) {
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
                    AskRole::User => render_user_turn(ui, turn, body_w),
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

fn render_user_turn(ui: &mut egui::Ui, turn: &crate::providers::AskTurn, body_w: f32) {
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
            wrapped_text(ui, &turn.text, inner_w, 13.0, theme::TEXT_PRIMARY, 20.0);
        });
}

fn render_ask_error(ui: &mut egui::Ui, err: &str, body_w: f32) -> bool {
    let mut open_config = false;
    Frame::new()
        .fill(theme::WARN_BANNER_BG)
        .stroke(Stroke::new(1.0, theme::WARN_BANNER_BORDER))
        .corner_radius(CornerRadius::same(theme::RADIUS_MD))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_width((body_w - 20.0).max(80.0));
            ui.set_max_width((body_w - 20.0).max(80.0));
            ui.add(
                egui::Label::new(RichText::new(err).size(12.0).color(theme::WARN_BANNER_TEXT))
                    .wrap(),
            );
            if needs_config(err) {
                ui.add_space(6.0);
                if quick_ask_chip_btn(ui, "Open config.json", true).clicked() {
                    open_config = true;
                }
            }
        });
    ui.add_space(8.0);

    open_config
}

fn render_context_controls(
    ui: &mut egui::Ui,
    state: &QuickAskState,
    body_w: f32,
    has_last_crop: bool,
    just_copied: bool,
) -> AskActions {
    let mut actions = AskActions::default();
    let has_answer = state.latest_assistant_text().is_some();
    let image_attachment_label = match &state.pending_attachment {
        Some(AskAttachment::Image { label, .. }) => Some(label.as_str()),
        _ => None,
    };
    let has_image_preview = image_attachment_label.is_some();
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
                        actions.remove = true;
                    }
                } else {
                    if quick_ask_chip_btn(ui, "+ Clipboard", false)
                        .on_hover_text("Attach text or image from clipboard")
                        .clicked()
                    {
                        actions.clipboard = true;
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
                        actions.last_snip = true;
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
                        actions.stop = true;
                    }
                } else if has_answer {
                    let label = if just_copied { "Copied" } else { "Copy" };
                    if quick_ask_chip_btn(ui, label, just_copied)
                        .on_hover_text("Copy latest answer")
                        .clicked()
                    {
                        actions.copy = true;
                    }
                }
            });
        });

        ui.add_space(8.0);
    }

    if let Some(img_label) = image_attachment_label {
        if render_quick_ask_image_preview(ui, body_w, img_label, state.pending_preview.as_ref()) {
            actions.remove = true;
        }
        ui.add_space(8.0);
    }

    actions
}

fn render_composer(
    ui: &mut egui::Ui,
    state: &mut QuickAskState,
    body_w: f32,
    input_id: egui::Id,
    input_focused: bool,
) -> bool {
    let mut submit_prompt = false;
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
                        render_input(ui, state, edit_w, input_id);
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

    submit_prompt
}

fn render_input(ui: &mut egui::Ui, state: &mut QuickAskState, edit_w: f32, input_id: egui::Id) {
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
}
