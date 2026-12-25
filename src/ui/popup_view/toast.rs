use super::*;
use crate::snip::SnipCommand;
use crate::ui::window;

pub(crate) fn render_v2_toast(
    app: &mut SnipPopupApp,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    hovered: bool,
) {
    let PopupContent::Toast { kind, .. } = &app.content else {
        return;
    };
    let action = egui::CentralPanel::default()
        .frame(Frame::NONE.fill(theme::BG_WINDOW))
        .show(ui, |ui| draw_card(ui, kind, hovered))
        .inner;
    match action {
        Some(Action::Dismiss) => app.dismiss_popup(ctx),
        Some(Action::Screenshot(command)) => app.screenshot_action(ctx, command),
        Some(Action::Pin) => app.pin_copied_toast_image(ctx),
        Some(Action::CopyRecording) => app.copy_recording_toast_file(ctx),
        Some(Action::OpenRecording) => app.open_recording_toast_file(ctx),
        Some(Action::Reveal(path)) => {
            window::reveal_in_explorer(&path);
            app.hide_popup(ctx);
        }
        None => {}
    }
}

fn draw_card(ui: &mut egui::Ui, kind: &ToastKind, hovered: bool) -> Option<Action> {
    let ctx = ui.ctx().clone();
    let rect = ui.max_rect();
    let media = matches!(
        kind,
        ToastKind::Screenshot { .. } | ToastKind::Unsaved { .. } | ToastKind::RecordingDone { .. }
    );
    let origin = if media {
        Pos2::new(rect.left() + 12., rect.center().y - 23.)
    } else {
        rect.min + Vec2::splat(16.)
    };
    let visual = Rect::from_min_size(
        origin,
        if media {
            Vec2::new(74., 46.)
        } else {
            Vec2::splat(18.)
        },
    );
    let mut warning = false;
    let (title, summary) = match kind {
        ToastKind::Ready {
            hotkey,
            override_print_screen,
        } => {
            let logo = crate::ui::brand::header_mark_texture(ui.ctx());
            egui::Image::new(&logo).paint_at(ui, visual);
            let also =
                if *override_print_screen && !crate::hotkey::is_bare_print_screen_spec(hotkey) {
                    " or PrtSc"
                } else {
                    ""
                };
            ("Reticle is ready", format!("Press {hotkey}{also} to snip"))
        }
        ToastKind::Notice {
            title,
            message,
            is_warning,
        } => {
            paint_status(ui.painter(), visual.center(), *is_warning);
            (title.as_str(), message.clone())
        }
        ToastKind::Screenshot {
            cropped,
            thumb,
            saved_path,
            headline,
        } => {
            paint_thumbnail(ui, visual, Some(thumb), false);
            if let Some(path) = saved_path {
                (
                    "Screenshot saved",
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                )
            } else {
                (
                    headline.unwrap_or("Copied to clipboard"),
                    format!("{} × {}", cropped.width, cropped.height),
                )
            }
        }
        ToastKind::Unsaved { thumb, error, .. } => {
            paint_thumbnail(ui, visual, Some(thumb), false);
            warning = true;
            ("Screenshot not saved", error.clone())
        }
        ToastKind::RecordingDone { artifact, thumb } => {
            paint_thumbnail(ui, visual, thumb.as_ref(), true);
            let title = if artifact.copied_to_clipboard {
                "Recording copied"
            } else {
                "Recording saved"
            };
            let secs = artifact.duration.as_secs();
            warning = artifact.warning.is_some();
            (
                title,
                artifact.warning.clone().unwrap_or_else(|| {
                    format!(
                        "{:02}:{:02} · {}",
                        secs / 60,
                        secs % 60,
                        format_file_size(artifact.size_bytes)
                    )
                }),
            )
        }
    };

    let show =
        hovered || ctx.egui_wants_keyboard_input() || ctx.input(|i| i.key_pressed(egui::Key::Tab));
    let recording = matches!(kind, ToastKind::RecordingDone { .. });
    let right = rect.right()
        - if recording {
            122.
        } else if media {
            94.
        } else {
            42.
        };
    let top = if media {
        rect.center().y
            - (ui.text_style_height(&egui::TextStyle::Body)
                + ui.text_style_height(&egui::TextStyle::Small)
                + 2.)
                * 0.5
    } else {
        rect.top() + 16.
    };
    let start = Pos2::new(visual.right() + 12., top);
    let words = Rect::from_min_max(start, Pos2::new(right, rect.bottom() - 6.));
    let mut text = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(words)
            .layout(Layout::top_down(Align::Min)),
    );
    text.spacing_mut().item_spacing.y = 2.;
    text.add(egui::Label::new(RichText::new(title).size(13.).strong()).truncate())
        .on_hover_text(title);
    if !summary.is_empty() {
        let color = if warning {
            theme::WARN_TEXT
        } else {
            theme::TEXT_TERTIARY
        };
        if media {
            text.add(egui::Label::new(RichText::new(&summary).size(12.).color(color)).truncate())
                .on_hover_text(&summary);
        } else {
            ScrollArea::vertical()
                .auto_shrink([false, true])
                .show(&mut text, |ui| {
                    ui.add(egui::Label::new(RichText::new(&summary).size(12.).color(color)).wrap());
                });
        }
    }
    if !show {
        return None;
    }
    let actions_rect = Rect::from_min_max(
        Pos2::new(
            right,
            if media {
                rect.center().y - 14.
            } else {
                rect.top() + 11.
            },
        ),
        Pos2::new(
            rect.right() - 10.,
            if media {
                rect.center().y + 14.
            } else {
                rect.top() + 39.
            },
        ),
    );
    let mut actions = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(actions_rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    actions.spacing_mut().item_spacing.x = 0.;
    if icon_button(&mut actions, "Dismiss", paint_close_icon) {
        return Some(Action::Dismiss);
    }
    match kind {
        ToastKind::Screenshot {
            saved_path: None,
            cropped,
            ..
        } => {
            if icon_button(&mut actions, "Save PNG", paint_download_icon) {
                return Some(Action::Screenshot(SnipCommand::SavePng));
            }
            // A pin shows the image at full size, so a stitched page would not fit on screen.
            if cropped.height as i32 <= cropped.screen_rect.height
                && icon_button(&mut actions, "Pin to screen", paint_pin_icon)
            {
                return Some(Action::Pin);
            }
        }
        ToastKind::Screenshot {
            saved_path: Some(path),
            ..
        } => {
            if icon_button(&mut actions, "Show in folder", paint_folder_icon) {
                return Some(Action::Reveal(path.clone()));
            }
            if icon_button(&mut actions, "Copy image", paint_copy_icon) {
                return Some(Action::Screenshot(SnipCommand::CopyImage));
            }
        }
        ToastKind::Unsaved { .. } => {
            if icon_button(&mut actions, "Save PNG", paint_download_icon) {
                return Some(Action::Screenshot(SnipCommand::SavePng));
            }
            if icon_button(&mut actions, "Copy image", paint_copy_icon) {
                return Some(Action::Screenshot(SnipCommand::CopyImage));
            }
        }
        ToastKind::RecordingDone { artifact, .. } => {
            if icon_button(&mut actions, "Show in folder", paint_folder_icon) {
                return Some(Action::Reveal(artifact.path.clone()));
            }
            if icon_button(&mut actions, "Open video", paint_play_icon) {
                return Some(Action::OpenRecording);
            }
            if icon_button(&mut actions, "Copy file", paint_copy_icon) {
                return Some(Action::CopyRecording);
            }
        }
        _ => {}
    }
    None
}

enum Action {
    Dismiss,
    Screenshot(SnipCommand),
    Pin,
    CopyRecording,
    OpenRecording,
    Reveal(std::path::PathBuf),
}

fn paint_thumbnail(ui: &egui::Ui, rect: Rect, thumb: Option<&egui::TextureHandle>, video: bool) {
    let p = ui.painter();
    p.rect_filled(rect, 6, theme::BG_CARD);
    if let Some(tex) = thumb {
        let size = tex.size_vec2();
        let scale = (rect.width() / size.x).max(rect.height() / size.y);
        let uv = Rect::from_center_size(Pos2::new(0.5, 0.5), rect.size() / (size * scale));
        egui::Image::new(tex)
            .uv(uv)
            .corner_radius(6)
            .paint_at(ui, rect);
    }
    p.rect_stroke(
        rect,
        6,
        Stroke::new(1., Color32::from_white_alpha(31)),
        StrokeKind::Inside,
    );
    if video {
        p.circle_filled(rect.center(), 11., Color32::from_black_alpha(200));
        paint_play_icon(p, rect.center(), Color32::WHITE);
    }
}

fn paint_status(p: &egui::Painter, c: Pos2, warning: bool) {
    let point = |x, y| c + Vec2::new(x, y);
    if warning {
        let stroke = Stroke::new(1.5, theme::WARN_TEXT);
        p.add(egui::Shape::closed_line(
            vec![point(-8., 6.), point(0., -8.), point(8., 6.)],
            stroke,
        ));
        p.line_segment([point(0., -2.), point(0., 1.)], stroke);
        p.circle_filled(point(0., 3.5), 0.9, theme::WARN_TEXT);
    } else {
        p.add(egui::Shape::line(
            vec![point(-6., 0.), point(-2., 4.), point(6., -4.)],
            Stroke::new(1.6, theme::OK_EMERALD),
        ));
    }
}

fn icon_button(ui: &mut egui::Ui, label: &str, paint: fn(&egui::Painter, Pos2, Color32)) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.), Sense::click());
    let active = response.hovered() || response.has_focus();
    if active {
        ui.painter()
            .rect_filled(rect, 7, theme::BG_OVERLAY_BTN_HOVER);
    }
    paint(
        ui.painter(),
        rect.center(),
        if active {
            Color32::WHITE
        } else {
            theme::TEXT_TERTIARY
        },
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(label)
        .clicked()
}

fn format_file_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1048576.)
    } else {
        format!("{} KB", bytes.div_ceil(1024).max(1))
    }
}

fn paint_folder_icon(p: &egui::Painter, c: Pos2, color: Color32) {
    let pts = [
        (-7., -5.),
        (-2., -5.),
        (0., -3.),
        (7., -3.),
        (7., 5.),
        (-7., 5.),
    ];
    p.add(egui::Shape::closed_line(
        pts.map(|(x, y)| c + Vec2::new(x, y)).to_vec(),
        Stroke::new(1.3, color),
    ));
}

#[test]
fn recording_can_be_copied_again_after_auto_copy() {
    let ctx = egui::Context::default();
    theme::apply_theme(&ctx);
    let kind = ToastKind::RecordingDone {
        thumb: None,
        artifact: crate::record::RecordArtifact {
            path: "test.mp4".into(),
            duration: std::time::Duration::from_secs(3),
            size_bytes: 2048,
            width: 1280,
            height: 720,
            fps: 30,
            had_audio: false,
            hardware_transforms_requested: false,
            copied_to_clipboard: true,
            warning: None,
            poster: None,
        },
    };
    let screen = Rect::from_min_size(
        Pos2::ZERO,
        Vec2::new(
            crate::ui::popup::TOAST_WIDTH,
            crate::ui::popup::TOAST_HEIGHT,
        ),
    );
    let pos = Pos2::new(screen.right() - 10. - 3.5 * 28., screen.center().y);
    let mut action = None;
    for press in [None, Some(true), Some(false)] {
        let mut input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        input.events.push(egui::Event::PointerMoved(pos));
        if let Some(pressed) = press {
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let mut out = ctx.run_ui(input, |ui| action = draw_card(ui, &kind, true));
        out.textures_delta.clear();
    }
    assert!(matches!(action, Some(Action::CopyRecording)));
}

#[test]
fn an_unsaved_screenshot_offers_both_ways_to_keep_it() {
    let ctx = egui::Context::default();
    theme::apply_theme(&ctx);
    let kind = ToastKind::Unsaved {
        cropped: std::sync::Arc::new(crate::capture::CroppedImage {
            width: 2,
            height: 2,
            rgba: Vec::new(),
            screen_rect: crate::capture::ScreenRect {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
        }),
        thumb: ctx.load_texture(
            "thumb",
            egui::ColorImage::filled([4, 4], Color32::BLACK),
            Default::default(),
        ),
        error: "failed to write the screenshot".into(),
    };
    let screen = Rect::from_min_size(
        Pos2::ZERO,
        Vec2::new(
            crate::ui::popup::TOAST_WIDTH,
            crate::ui::popup::TOAST_HEIGHT,
        ),
    );
    // Dismiss is at the right end, then these two.
    for (places, wanted) in [(1.5, SnipCommand::SavePng), (2.5, SnipCommand::CopyImage)] {
        let pos = Pos2::new(screen.right() - 10. - places * 28., screen.center().y);
        let mut action = None;
        let mut title_elided = None;
        for press in [None, Some(true), Some(false)] {
            let mut input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            input.events.push(egui::Event::PointerMoved(pos));
            if let Some(pressed) = press {
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut out = ctx.run_ui(input, |ui| action = draw_card(ui, &kind, true));
            out.textures_delta.clear();
            title_elided = out.shapes.iter().find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.job.text == "Screenshot not saved" => {
                    Some(text.galley.elided)
                }
                _ => None,
            });
        }
        assert!(matches!(action, Some(Action::Screenshot(command)) if command == wanted));
        assert_eq!(title_elided, Some(false));
    }
}

#[test]
fn every_scrolling_capture_title_fits_the_notification() {
    use crate::scroll::EndReason::*;
    let ctx = egui::Context::default();
    theme::apply_theme(&ctx);
    let thumb = ctx.load_texture(
        "thumb",
        egui::ColorImage::filled([4, 4], Color32::BLACK),
        Default::default(),
    );
    let size = Vec2::new(
        crate::ui::popup::TOAST_WIDTH,
        crate::ui::popup::TOAST_HEIGHT,
    );
    for reason in [ReachedEnd, Stopped, SizeLimit, LostTrack, NothingScrolled] {
        let kind = ToastKind::Screenshot {
            // The widest region and tallest result a capture can report.
            cropped: std::sync::Arc::new(crate::capture::CroppedImage {
                width: 3840,
                height: 30_000,
                rgba: Vec::new(),
                screen_rect: crate::capture::ScreenRect {
                    x: 0,
                    y: 0,
                    width: 3840,
                    height: 2160,
                },
            }),
            thumb: thumb.clone(),
            saved_path: None,
            headline: Some(reason.headline()),
        };
        let mut shown = Vec::new();
        // Fonts load on the first frame, so check the second.
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                draw_card(ui, &kind, false);
            });
            out.textures_delta.clear();
            shown = out
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => {
                        Some((text.galley.job.text.clone(), text.galley.elided))
                    }
                    _ => None,
                })
                .collect();
        }
        assert_eq!(
            shown,
            [
                (reason.headline().to_owned(), false),
                ("3840 × 30000".to_owned(), false)
            ],
            "{reason:?}"
        );
    }
}
