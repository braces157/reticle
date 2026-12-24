use super::*;

pub(crate) fn render_v2_toast(
    app: &mut SnipPopupApp,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    hovered: bool,
) {
    let mut action = None;
    let toast_bg = Color32::from_rgb(20, 20, 25);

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
                            } => render_ready(ui, hotkey, *override_print_screen, hovered),
                            ToastKind::CopiedImage { cropped, thumb } => {
                                render_copied(ui, cropped, thumb, hovered)
                            }
                            ToastKind::RecordingDone { artifact, thumb } => {
                                render_recording_done(ui, artifact, thumb.as_ref(), hovered)
                            }
                            ToastKind::Notice {
                                title,
                                message,
                                is_warning,
                            } => render_notice(ui, title, message, *is_warning),
                        }
                        if hovered {
                            action = toast_actions(ui, kind);
                        }
                    });
                });

            if !hovered && progress > 0.005 {
                paint_toast_progress_bar(ui.painter(), full_rect, progress);
            }
        });

    match action {
        Some(ToastAction::Dismiss) => app.hide_popup(ctx),
        Some(ToastAction::Pin) => app.pin_copied_toast_image(ctx),
        Some(ToastAction::Save) => app.save_copied_toast_image(),
        Some(ToastAction::Snip) => app.trigger_snip_overlay(ctx),
        Some(ToastAction::CopyRecording) => app.copy_recording_toast_file(ctx),
        Some(ToastAction::OpenRecording) => app.open_recording_toast_file(ctx),
        Some(ToastAction::RevealRecording) => app.reveal_recording_toast_file(ctx),
        None => {}
    }
}

enum ToastAction {
    Dismiss,
    Pin,
    Save,
    Snip,
    CopyRecording,
    OpenRecording,
    RevealRecording,
}

fn toast_actions(ui: &mut egui::Ui, kind: &ToastKind) -> Option<ToastAction> {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if !matches!(kind, ToastKind::Notice { .. }) {
            ui.spacing_mut().item_spacing.x = 2.0;
        }
        let dismiss = toast_icon_btn(ui, true, "Dismiss", paint_close_icon);
        let action = match kind {
            ToastKind::Ready { .. } => {
                toast_icon_btn(ui, false, "New snip", paint_area_icon).then_some(ToastAction::Snip)
            }
            ToastKind::CopiedImage { .. } => {
                let save = toast_icon_btn(ui, false, "Save PNG", paint_download_icon);
                let pin = toast_icon_btn(ui, false, "Pin to screen", paint_pin_icon);
                let snip = toast_icon_btn(ui, false, "New snip", paint_highlight_tool_icon);
                pin.then_some(ToastAction::Pin)
                    .or(save.then_some(ToastAction::Save))
                    .or(snip.then_some(ToastAction::Snip))
            }
            ToastKind::RecordingDone { .. } => {
                let reveal = toast_icon_btn(ui, false, "Show in folder", paint_folder_icon);
                let open = toast_icon_btn(ui, false, "Open video", paint_play_icon);
                let copy = toast_icon_btn(ui, false, "Copy file", paint_copy_icon);
                copy.then_some(ToastAction::CopyRecording)
                    .or(open.then_some(ToastAction::OpenRecording))
                    .or(reveal.then_some(ToastAction::RevealRecording))
            }
            ToastKind::Notice { .. } => None,
        };
        dismiss.then_some(ToastAction::Dismiss).or(action)
    })
    .inner
}

fn render_ready(ui: &mut egui::Ui, hotkey: &str, override_print_screen: bool, hovered: bool) {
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
                ui.label(RichText::new("Press").size(12.0).color(theme::TEXT_MUTED));
                let pretty_hk = hotkey.replace('+', " ");
                paint_kbd_chip(ui, &pretty_hk);
                if override_print_screen && !crate::hotkey::is_bare_print_screen_spec(hotkey) {
                    ui.label(RichText::new("or").size(12.0).color(theme::TEXT_MUTED));
                    paint_kbd_chip(ui, "PrtSc");
                }
                ui.label(RichText::new("to snip").size(12.0).color(theme::TEXT_MUTED));
            });
        }
    });
}

fn render_copied(
    ui: &mut egui::Ui,
    cropped: &crate::capture::CroppedImage,
    thumb: &egui::TextureHandle,
    hovered: bool,
) {
    paint_image_toast_thumb(ui, thumb);

    let suffix = if hovered { "" } else { " ·" };
    let dims = format!("{} × {}{suffix}", cropped.width, cropped.height);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            RichText::new("Copied to clipboard")
                .size(13.5)
                .strong()
                .color(theme::TEXT_PRIMARY),
        );
        if hovered {
            ui.label(RichText::new(dims).size(12.0).color(theme::TEXT_MUTED));
        } else {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(RichText::new(dims).size(12.0).color(theme::TEXT_MUTED));
                paint_kbd_chip(ui, "Ctrl V");
                ui.label(
                    RichText::new("to paste")
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                );
            });
        }
    });
}

fn render_recording_done(
    ui: &mut egui::Ui,
    artifact: &crate::record::RecordArtifact,
    thumb: Option<&egui::TextureHandle>,
    hovered: bool,
) {
    paint_recording_toast_badge(ui, thumb, artifact.warning.is_some());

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
            ui.label(RichText::new(&meta).size(12.0).color(theme::TEXT_MUTED));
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

fn render_notice(ui: &mut egui::Ui, title: &str, message: &str, is_warning: bool) {
    paint_notice_toast_badge(ui, is_warning);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            RichText::new(title)
                .size(13.5)
                .strong()
                .color(theme::TEXT_PRIMARY),
        );
        ui.add(egui::Label::new(RichText::new(message).size(12.0).color(theme::TEXT_MUTED)).wrap());
    });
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

fn paint_image_toast_thumb(ui: &mut egui::Ui, thumb: &egui::TextureHandle) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
    let p = ui.painter();
    let r = CornerRadius::same(theme::RADIUS_MD);
    p.rect_filled(rect, r, Color32::from_rgb(24, 26, 36));
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    let inner = rect.shrink(1.0);
    p.image(thumb.id(), inner, uv, Color32::WHITE);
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
        p.line_segment(
            [
                Pos2::new(c.x - 4.5, c.y + 0.5),
                Pos2::new(c.x - 1.0, c.y + 4.0),
            ],
            s,
        );
        p.line_segment(
            [
                Pos2::new(c.x - 1.0, c.y + 4.0),
                Pos2::new(c.x + 5.2, c.y - 3.6),
            ],
            s,
        );
    }
}

fn paint_toast_ok_badge(p: &egui::Painter, thumb: Rect) {
    let c = Pos2::new(thumb.right() - 7.0, thumb.bottom() - 7.0);
    p.circle_filled(c, 10.0, Color32::from_rgb(20, 20, 25));
    p.circle_filled(c, 8.0, theme::OK_EMERALD);
    let s = Stroke::new(2.0, Color32::from_rgb(6, 33, 15));
    p.line_segment(
        [
            Pos2::new(c.x - 3.2, c.y + 0.2),
            Pos2::new(c.x - 0.8, c.y + 2.6),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 0.8, c.y + 2.6),
            Pos2::new(c.x + 3.4, c.y - 2.2),
        ],
        s,
    );
}

fn paint_kbd_chip(ui: &mut egui::Ui, label: &str) {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::monospace(10.5),
        theme::TEXT_TERTIARY,
    );
    let (rect, _) = ui.allocate_exact_size(Vec2::new(galley.size().x + 8.0, 17.0), Sense::hover());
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
