use crate::capture::ScreenRect;
use crate::record::{RecordQuality, RecordSettings};
use crate::snip::annotate::{rgba_to_c32, AnnotationTool, StrokeSize, PALETTE};
use crate::snip::state::{CaptureShape, OverlayIntent, SnipCommand};
use crate::ui::theme;
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Margin, Pos2, Rect, Sense, Shadow,
    Stroke, StrokeKind, Vec2,
};

pub fn dim_color() -> Color32 {
    Color32::from_rgba_unmultiplied(4, 4, 8, 153)
}

pub const SEL_ACCENT: Color32 = theme::ACCENT_PICK;

pub struct DrawBarViewState {
    pub active_tool: Option<AnnotationTool>,
    pub active_color: [u8; 4],
    pub can_undo: bool,
    pub can_redo: bool,
    pub color_popover_open: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawBarEvent {
    ToggleTool(AnnotationTool),
    ToggleColorPopover,
    SelectColor([u8; 4]),
    SelectSize(StrokeSize),
    Undo,
    Redo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeBarEvent {
    SetIntent(OverlayIntent),
    SelectShape(CaptureShape),
    CaptureAllDisplays,
    DelayRecapture,
    ToggleSystemAudio,
    ToggleMic,
    CycleRecordCountdown,
    ToggleRecordSettingsPopover,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordSettingsPopoverEvent {
    Quality,
    Fps,
    AutoCopy,
    Cursor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordBarEvent {
    StartRecord,
    ToggleSystemAudio,
    ToggleMic,
    CycleCountdown,
    SwitchToStill,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionsBarEvent {
    Command(SnipCommand),
    SwitchToRecord,
}

fn overlay_bar_frame() -> Frame {
    Frame::new()
        .fill(theme::BG_OVERLAY_BAR)
        .stroke(Stroke::new(1.0, theme::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(theme::RADIUS_LG))
        .inner_margin(Margin::same(6))
        .shadow(Shadow {
            offset: [0, 12],
            blur: 32,
            spread: 0,
            color: Color32::from_black_alpha(115),
        })
}

/// Top-center Windows 11 Snipping Tool–style unified Screenshot / Record mode bar (`48px` tall).
/// Returns `(event, gear_button_rect)` so the optional recording settings popover can anchor to `[⚙]`.
pub fn render_capture_mode_bar(
    ui: &mut egui::Ui,
    intent: OverlayIntent,
    active_shape: CaptureShape,
    monitor_count: usize,
    record_settings: &RecordSettings,
    record_settings_open: bool,
) -> (Option<ModeBarEvent>, Option<Rect>) {
    let mut event = None;
    let mut gear_rect = None;
    overlay_bar_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);

            if let Some(next_intent) = intent_switcher(ui, intent) {
                event = Some(ModeBarEvent::SetIntent(next_intent));
            }

            toolbar_divider(ui);

            if square_icon_btn(
                ui,
                active_shape == CaptureShape::Area,
                true,
                if intent == OverlayIntent::Record {
                    "Area record (A · Tab)"
                } else {
                    "Area snip (A · Tab)"
                },
                paint_area_icon,
            ) {
                event = Some(ModeBarEvent::SelectShape(CaptureShape::Area));
            }
            if square_icon_btn(
                ui,
                active_shape == CaptureShape::Window,
                true,
                if intent == OverlayIntent::Record {
                    "Window record (W · Tab)"
                } else {
                    "Window snip (W · Tab)"
                },
                paint_window_icon,
            ) {
                event = Some(ModeBarEvent::SelectShape(CaptureShape::Window));
            }
            if square_icon_btn(
                ui,
                active_shape == CaptureShape::FullScreen,
                true,
                if monitor_count > 1 {
                    "Full Screen — click a display (F · Tab)"
                } else {
                    "Full Screen (F · Tab)"
                },
                paint_monitor_icon,
            ) {
                event = Some(ModeBarEvent::SelectShape(CaptureShape::FullScreen));
            }
            if intent == OverlayIntent::Still
                && square_icon_btn(
                    ui,
                    active_shape == CaptureShape::AllDisplays,
                    true,
                    if monitor_count > 1 {
                        "All displays combined (Tab)"
                    } else {
                        "All displays combined"
                    },
                    paint_all_displays_icon,
                )
            {
                event = Some(ModeBarEvent::CaptureAllDisplays);
            }

            toolbar_divider(ui);

            if intent == OverlayIntent::Still {
                if square_icon_btn(
                    ui,
                    false,
                    true,
                    "Capture after 3s delay",
                    paint_stopwatch_icon,
                ) {
                    event = Some(ModeBarEvent::DelayRecapture);
                }
            } else {
                if toggle_audio_btn(
                    ui,
                    record_settings.system_audio,
                    false,
                    if record_settings.system_audio {
                        "System audio: On — click to mute"
                    } else {
                        "System audio: Off — click to enable"
                    },
                    paint_speaker_icon,
                    paint_speaker_muted_icon,
                ) {
                    event = Some(ModeBarEvent::ToggleSystemAudio);
                }
                if toggle_audio_btn(
                    ui,
                    record_settings.mic,
                    true,
                    if record_settings.mic {
                        "Microphone: Live — click to mute"
                    } else {
                        "Microphone: Off — click to enable"
                    },
                    paint_mic_icon,
                    paint_mic_muted_icon,
                ) {
                    event = Some(ModeBarEvent::ToggleMic);
                }
                if countdown_chip_btn(ui, record_settings.countdown_secs) {
                    event = Some(ModeBarEvent::CycleRecordCountdown);
                }
                let (g_rect, g_clicked) = gear_toggle_btn(ui, record_settings_open);
                gear_rect = Some(g_rect);
                if g_clicked {
                    event = Some(ModeBarEvent::ToggleRecordSettingsPopover);
                }
            }

            if square_icon_btn(ui, false, true, "Cancel (Esc)", paint_close_icon) {
                event = Some(ModeBarEvent::Cancel);
            }
        });
    });
    (event, gear_rect)
}

/// Compact Obsidian recording settings popover (`~240px` wide) anchored to `[⚙]`.
pub fn render_record_settings_popover(
    ui: &mut egui::Ui,
    settings: &RecordSettings,
) -> Option<RecordSettingsPopoverEvent> {
    let mut event = None;
    overlay_bar_frame().show(ui, |ui| {
        ui.set_min_width(228.0);
        ui.set_max_width(248.0);
        ui.spacing_mut().item_spacing = Vec2::new(0.0, 6.0);

        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Quality")
                    .size(12.0)
                    .color(theme::TEXT_TERTIARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);
                if popover_chip(ui, "Full (Native)", settings.quality == RecordQuality::Full)
                    && settings.quality != RecordQuality::Full
                {
                    event = Some(RecordSettingsPopoverEvent::Quality);
                }
                if popover_chip(ui, "Share (1080p)", settings.quality == RecordQuality::Share)
                    && settings.quality != RecordQuality::Share
                {
                    event = Some(RecordSettingsPopoverEvent::Quality);
                }
            });
        });

        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Frame rate")
                    .size(12.0)
                    .color(theme::TEXT_TERTIARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);
                if popover_chip(ui, "60 fps", settings.fps == 60) && settings.fps != 60 {
                    event = Some(RecordSettingsPopoverEvent::Fps);
                }
                if popover_chip(ui, "30 fps", settings.fps == 30) && settings.fps != 30 {
                    event = Some(RecordSettingsPopoverEvent::Fps);
                }
            });
        });

        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Auto-copy file")
                    .size(12.0)
                    .color(theme::TEXT_TERTIARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if settings.auto_copy { "On" } else { "Off" };
                if popover_chip(ui, label, settings.auto_copy) {
                    event = Some(RecordSettingsPopoverEvent::AutoCopy);
                }
            });
        });

        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Capture cursor")
                    .size(12.0)
                    .color(theme::TEXT_TERTIARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if settings.capture_cursor { "On" } else { "Off" };
                if popover_chip(ui, label, settings.capture_cursor) {
                    event = Some(RecordSettingsPopoverEvent::Cursor);
                }
            });
        });
    });
    event
}

/// Compact 48px Obsidian bar rendered below/above the locked selection in Record mode.
///
/// Button tooltips flip **above** the bar automatically whenever the bar sits near the bottom
/// edge of `mon_logical` (e.g. full-monitor recording) and stay clamped within `mon_logical`.
pub fn render_record_confirm_bar(
    ui: &mut egui::Ui,
    sel_phys: ScreenRect,
    settings: &RecordSettings,
    mon_logical: Rect,
) -> Option<RecordBarEvent> {
    let mut event = None;
    let even_w = (sel_phys.width & !1).max(0);
    let even_h = (sel_phys.height & !1).max(0);
    let dims = format!("{even_w} × {even_h}");
    let tip_bounds = Some(mon_logical);

    overlay_bar_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);

            // Dimension readout
            let galley = ui
                .painter()
                .layout_no_wrap(dims, FontId::monospace(12.0), theme::TEXT_SECONDARY);
            let (d_rect, _) = ui.allocate_exact_size(
                Vec2::new(galley.size().x + 12.0, 36.0),
                Sense::hover(),
            );
            ui.painter().galley(
                Pos2::new(d_rect.left() + 6.0, d_rect.center().y - galley.size().y * 0.5),
                galley,
                theme::TEXT_SECONDARY,
            );

            toolbar_divider(ui);

            if toggle_audio_btn_ex(
                ui,
                settings.system_audio,
                false,
                if settings.system_audio {
                    "System audio: On — click to mute"
                } else {
                    "System audio: Off — click to enable"
                },
                paint_speaker_icon,
                paint_speaker_muted_icon,
                tip_bounds,
            ) {
                event = Some(RecordBarEvent::ToggleSystemAudio);
            }
            if toggle_audio_btn_ex(
                ui,
                settings.mic,
                true,
                if settings.mic {
                    "Microphone: Live — click to mute"
                } else {
                    "Microphone: Off — click to enable"
                },
                paint_mic_icon,
                paint_mic_muted_icon,
                tip_bounds,
            ) {
                event = Some(RecordBarEvent::ToggleMic);
            }
            if countdown_chip_btn_ex(ui, settings.countdown_secs, tip_bounds) {
                event = Some(RecordBarEvent::CycleCountdown);
            }

            toolbar_divider(ui);

            if square_icon_btn_ex(
                ui,
                false,
                true,
                "Switch to screenshot mode (preserving selection)",
                paint_camera_icon,
                tip_bounds,
            ) {
                event = Some(RecordBarEvent::SwitchToStill);
            }
            if square_icon_btn_ex(ui, false, true, "Cancel (Esc)", paint_close_icon, tip_bounds) {
                event = Some(RecordBarEvent::Cancel);
            }

            ui.add_space(4.0);
            if vermilion_record_cta(ui, "Record", "Start recording (Enter / R)", tip_bounds) {
                event = Some(RecordBarEvent::StartRecord);
            }
        });
    });
    event
}

/// Top-right selection Actions Bar (`48px` tall): Pin, Save, Record | Text, Translate, Ask, Explain, white Copy.
pub fn render_actions_bar(ui: &mut egui::Ui) -> Option<ActionsBarEvent> {
    let mut ev = None;
    overlay_bar_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);

            if square_icon_btn(ui, false, true, "Pin to screen (P)", paint_pin_icon) {
                ev = Some(ActionsBarEvent::Command(SnipCommand::PinToScreen));
            }
            if square_icon_btn(ui, false, true, "Save PNG (Ctrl+S)", paint_download_icon) {
                ev = Some(ActionsBarEvent::Command(SnipCommand::SavePng));
            }
            if square_icon_btn(ui, false, true, "Record this area (R)", paint_video_icon) {
                ev = Some(ActionsBarEvent::SwitchToRecord);
            }

            toolbar_divider(ui);

            if labeled_action_btn(
                ui,
                "Text",
                false,
                "Extract text on-device (O)",
                paint_text_scan_icon,
            ) {
                ev = Some(ActionsBarEvent::Command(SnipCommand::OcrCopy));
            }
            if labeled_action_btn(
                ui,
                "Translate",
                false,
                "Translate selection (T)",
                paint_translate_icon,
            ) {
                ev = Some(ActionsBarEvent::Command(SnipCommand::Translate));
            }
            if labeled_action_btn(
                ui,
                "Ask",
                false,
                "Quick AI Ask (Q)",
                paint_ask_icon,
            ) {
                ev = Some(ActionsBarEvent::Command(SnipCommand::QuickAsk));
            }
            if labeled_action_btn(
                ui,
                "Explain",
                false,
                "Explain code or content (E)",
                paint_sparkle_icon,
            ) {
                ev = Some(ActionsBarEvent::Command(SnipCommand::ExplainCode));
            }

            ui.add_space(4.0);
            if labeled_action_btn(
                ui,
                "Copy",
                true,
                "Copy image to clipboard (Enter / Ctrl+C)",
                paint_copy_icon,
            ) {
                ev = Some(ActionsBarEvent::Command(SnipCommand::CopyImage));
            }
        });
    });
    ev
}

/// Bottom-center Drawing Tools Bar (`48px` tall): 6 tools | single color swatch | Undo, Redo.
/// Returns `(event, swatch_center_x)` so the optional color/size popover can anchor to the dot.
pub fn render_draw_tools_bar(
    ui: &mut egui::Ui,
    state: &DrawBarViewState,
) -> (Option<DrawBarEvent>, Option<Rect>) {
    let mut event = None;
    let mut swatch_rect = None;

    overlay_bar_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);

            for (tool, tip, icon_fn) in [
                (
                    AnnotationTool::Rect,
                    "Rectangle (1)",
                    paint_rect_tool_icon as fn(&egui::Painter, Pos2, Color32),
                ),
                (AnnotationTool::Arrow, "Arrow (2)", paint_arrow_tool_icon),
                (AnnotationTool::Pen, "Pen (3)", paint_pen_tool_icon),
                (
                    AnnotationTool::Highlight,
                    "Highlighter (4)",
                    paint_highlight_tool_icon,
                ),
                (AnnotationTool::Mosaic, "Mosaic (5)", paint_mosaic_tool_icon),
                (AnnotationTool::Text, "Text (6)", paint_text_tool_icon),
            ] {
                if square_icon_btn(ui, state.active_tool == Some(tool), true, tip, icon_fn) {
                    event = Some(DrawBarEvent::ToggleTool(tool));
                }
            }

            toolbar_divider(ui);

            let (s_rect, clicked) =
                swatch_trigger_btn(ui, state.active_color, state.color_popover_open);
            swatch_rect = Some(s_rect);
            if clicked {
                event = Some(DrawBarEvent::ToggleColorPopover);
            }

            toolbar_divider(ui);

            if square_icon_btn(
                ui,
                false,
                state.can_undo,
                "Undo (Ctrl+Z)",
                paint_undo_icon,
            ) {
                event = Some(DrawBarEvent::Undo);
            }
            if square_icon_btn(
                ui,
                false,
                state.can_redo,
                "Redo (Ctrl+Y)",
                paint_redo_icon,
            ) {
                event = Some(DrawBarEvent::Redo);
            }
        });
    });

    (event, swatch_rect)
}

/// Compact floating color & stroke-size popover opened when clicking the single color dot.
pub fn render_color_size_popover(
    ui: &mut egui::Ui,
    active_color: [u8; 4],
    stroke_size: StrokeSize,
) -> Option<DrawBarEvent> {
    let mut event = None;
    overlay_bar_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 0.0);

            for &col in &PALETTE {
                if color_swatch_dot(ui, col, active_color == col) {
                    event = Some(DrawBarEvent::SelectColor(col));
                }
            }

            toolbar_divider(ui);

            for (size, tip, dot_r) in [
                (StrokeSize::Thin, "Thin stroke", 2.4f32),
                (StrokeSize::Medium, "Medium stroke", 4.0f32),
                (StrokeSize::Thick, "Thick stroke", 5.8f32),
            ] {
                let active = stroke_size == size;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
                let hovered = resp.hovered();
                let bg = if active {
                    theme::BG_OVERLAY_BTN_ON
                } else if hovered {
                    theme::BG_OVERLAY_BTN_HOVER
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
                    p.rect_filled(rect, CornerRadius::same(theme::RADIUS_SM), bg);
                }
                if active {
                    paint_active_vermilion_bar(p, rect);
                }
                p.circle_filled(rect.center() + Vec2::new(0.0, -1.0), dot_r, fg);
                if hovered {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if resp.on_hover_text(tip).clicked() {
                    event = Some(DrawBarEvent::SelectSize(size));
                }
            }
        });
    });
    event
}

fn intent_switcher(ui: &mut egui::Ui, intent: OverlayIntent) -> Option<OverlayIntent> {
    let mut switched = None;
    Frame::new()
        .fill(theme::BG_SEGMENT_TRACK)
        .stroke(Stroke::new(1.0, theme::BORDER_HAIRLINE))
        .corner_radius(CornerRadius::same(theme::RADIUS_MD))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);

                let still_active = intent == OverlayIntent::Still;
                let (s_rect, s_resp) = ui.allocate_exact_size(Vec2::new(34.0, 30.0), Sense::click());
                let s_hov = s_resp.hovered();
                if still_active {
                    ui.painter().rect_filled(
                        s_rect,
                        CornerRadius::same(theme::RADIUS_SM),
                        theme::BG_PILL_ACTIVE,
                    );
                    ui.painter().rect_stroke(
                        s_rect,
                        CornerRadius::same(theme::RADIUS_SM),
                        Stroke::new(1.0, theme::BORDER_SUBTLE),
                        StrokeKind::Inside,
                    );
                } else if s_hov {
                    ui.painter().rect_filled(
                        s_rect,
                        CornerRadius::same(theme::RADIUS_SM),
                        theme::BG_OVERLAY_BTN_HOVER,
                    );
                }
                let s_fg = if still_active || s_hov {
                    Color32::WHITE
                } else {
                    theme::TEXT_TERTIARY
                };
                paint_camera_icon(ui.painter(), s_rect.center(), s_fg);
                if s_hov {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if s_resp.on_hover_text("Screenshot mode").clicked() && !still_active {
                    switched = Some(OverlayIntent::Still);
                }

                let rec_active = intent == OverlayIntent::Record;
                let (r_rect, r_resp) = ui.allocate_exact_size(Vec2::new(34.0, 30.0), Sense::click());
                let r_hov = r_resp.hovered();
                if rec_active {
                    ui.painter().rect_filled(
                        r_rect,
                        CornerRadius::same(theme::RADIUS_SM),
                        theme::ACCENT_TINT,
                    );
                    ui.painter().rect_stroke(
                        r_rect,
                        CornerRadius::same(theme::RADIUS_SM),
                        Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(255, 77, 46, 120),
                        ),
                        StrokeKind::Inside,
                    );
                } else if r_hov {
                    ui.painter().rect_filled(
                        r_rect,
                        CornerRadius::same(theme::RADIUS_SM),
                        theme::BG_OVERLAY_BTN_HOVER,
                    );
                }
                let r_fg = if rec_active || r_hov {
                    Color32::WHITE
                } else {
                    theme::TEXT_TERTIARY
                };
                paint_video_icon(ui.painter(), r_rect.center(), r_fg);
                if rec_active {
                    ui.painter().circle_filled(
                        Pos2::new(r_rect.right() - 5.0, r_rect.top() + 5.0),
                        2.5,
                        theme::ACCENT_PICK,
                    );
                }
                if r_hov {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if r_resp.on_hover_text("Record video mode (R)").clicked() && !rec_active {
                    switched = Some(OverlayIntent::Record);
                }
            });
        });
    switched
}

/// Renders a crisp Obsidian tooltip pill anchored directly above `btn_rect` when near the bottom
/// of `mon_logical`, or below `btn_rect` otherwise, clamped cleanly within `mon_logical`.
fn show_anchored_tooltip(
    ui: &egui::Ui,
    btn_rect: Rect,
    resp: &egui::Response,
    tooltip: &str,
    mon_logical: Option<Rect>,
) {
    let Some(mon) = mon_logical else {
        let _ = resp.clone().on_hover_text(tooltip);
        return;
    };
    if !resp.hovered() {
        return;
    }

    let ctx = ui.ctx();
    let galley = ui
        .painter()
        .layout_no_wrap(tooltip.to_string(), FontId::proportional(11.5), theme::TEXT_PRIMARY);
    let pad = Vec2::new(9.0, 5.0);
    let tip_size = galley.size() + pad * 2.0;
    let margin = 8.0;
    let gap = 10.0;

    let prefer_above = btn_rect.bottom() + gap + tip_size.y + 12.0 > mon.bottom();
    let x = (btn_rect.center().x - tip_size.x * 0.5).clamp(
        mon.left() + margin,
        (mon.right() - tip_size.x - margin).max(mon.left() + margin),
    );
    let y = if prefer_above {
        (btn_rect.top() - gap - tip_size.y).max(mon.top() + margin)
    } else {
        (btn_rect.bottom() + gap).min((mon.bottom() - tip_size.y - margin).max(mon.top() + margin))
    };

    egui::Area::new(egui::Id::unique((
        "reticle-anchored-tooltip",
        btn_rect.min.x.to_bits(),
        btn_rect.min.y.to_bits(),
    )))
    .order(egui::Order::Tooltip)
    .interactable(false)
    .fixed_pos(Pos2::new(x, y))
    .show(ctx, |ui| {
        Frame::new()
            .fill(theme::BG_OVERLAY_BAR)
            .stroke(Stroke::new(1.0, theme::BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(theme::RADIUS_SM))
            .inner_margin(Margin::symmetric(9, 5))
            .shadow(Shadow {
                offset: [0, 6],
                blur: 16,
                spread: 0,
                color: Color32::from_black_alpha(120),
            })
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(tooltip)
                        .size(11.5)
                        .color(theme::TEXT_PRIMARY),
                );
            });
    });
}

fn toggle_audio_btn(
    ui: &mut egui::Ui,
    active: bool,
    vermilion_when_active: bool,
    tooltip: &str,
    paint_on: fn(&egui::Painter, Pos2, Color32),
    paint_off: fn(&egui::Painter, Pos2, Color32),
) -> bool {
    toggle_audio_btn_ex(
        ui,
        active,
        vermilion_when_active,
        tooltip,
        paint_on,
        paint_off,
        None,
    )
}

fn toggle_audio_btn_ex(
    ui: &mut egui::Ui,
    active: bool,
    vermilion_when_active: bool,
    tooltip: &str,
    paint_on: fn(&egui::Painter, Pos2, Color32),
    paint_off: fn(&egui::Painter, Pos2, Color32),
    mon_logical: Option<Rect>,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();

    let (bg, border, fg) = if active && vermilion_when_active {
        (
            Color32::from_rgba_unmultiplied(255, 77, 46, if hovered { 58 } else { 42 }),
            Some(Color32::from_rgba_unmultiplied(255, 77, 46, 165)),
            Color32::WHITE,
        )
    } else if active {
        (
            if hovered {
                theme::BG_OVERLAY_BTN_ON
            } else {
                theme::BG_OVERLAY_BTN_HOVER
            },
            None,
            Color32::WHITE,
        )
    } else {
        (
            if hovered {
                theme::BG_OVERLAY_BTN_HOVER
            } else {
                Color32::TRANSPARENT
            },
            None,
            if hovered {
                theme::TEXT_SECONDARY
            } else {
                theme::TEXT_MUTED
            },
        )
    };

    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), bg);
    }
    if let Some(b) = border {
        p.rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS_MD),
            Stroke::new(1.0, b),
            StrokeKind::Inside,
        );
    }
    if active && !vermilion_when_active {
        paint_active_vermilion_bar(p, rect);
    }
    if active {
        paint_on(p, rect.center(), fg);
    } else {
        paint_off(p, rect.center(), fg);
    }

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    show_anchored_tooltip(ui, rect, &resp, tooltip, mon_logical);
    resp.clicked()
}

fn countdown_chip_btn(ui: &mut egui::Ui, secs: u8) -> bool {
    countdown_chip_btn_ex(ui, secs, None)
}

fn countdown_chip_btn_ex(ui: &mut egui::Ui, secs: u8, mon_logical: Option<Rect>) -> bool {
    let active = secs > 0;
    let label = if active { format!("{secs}s") } else { String::new() };
    let (width, galley) = if active {
        let g = ui.painter().layout_no_wrap(
            label,
            FontId::monospace(10.5),
            theme::TEXT_PRIMARY,
        );
        (36.0 + g.size().x + 6.0, Some(g))
    } else {
        (36.0, None)
    };

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();

    let bg = if active {
        theme::BG_OVERLAY_BTN_ON
    } else if hovered {
        theme::BG_OVERLAY_BTN_HOVER
    } else {
        Color32::TRANSPARENT
    };
    let fg = if active || hovered {
        Color32::WHITE
    } else {
        Color32::from_rgb(212, 212, 216)
    };

    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), bg);
    }
    if active {
        paint_active_vermilion_bar(p, rect);
    }

    if let Some(g) = galley {
        let icon_c = Pos2::new(rect.left() + 16.0, rect.center().y);
        paint_stopwatch_icon(p, icon_c, fg);
        let badge_size = Vec2::new(g.size().x + 8.0, 18.0);
        let badge = Rect::from_center_size(
            Pos2::new(rect.right() - badge_size.x * 0.5 - 6.0, rect.center().y),
            badge_size,
        );
        p.rect_filled(badge, CornerRadius::same(5), theme::ACCENT_TINT);
        p.rect_stroke(
            badge,
            CornerRadius::same(5),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 77, 46, 120)),
            StrokeKind::Inside,
        );
        p.galley(
            Pos2::new(badge.left() + 4.0, badge.center().y - g.size().y * 0.5),
            g,
            theme::TEXT_PRIMARY,
        );
    } else {
        paint_stopwatch_icon(p, rect.center(), fg);
    }

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let tip = match secs {
        0 => "Countdown: Off / 3s / 5s — click to cycle",
        3 => "Countdown: 3s (Off / 3s / 5s) — click to cycle",
        5 => "Countdown: 5s (Off / 3s / 5s) — click to cycle",
        _ => "Countdown: Custom (Off / 3s / 5s) — click to cycle",
    };
    show_anchored_tooltip(ui, rect, &resp, tip, mon_logical);
    resp.clicked()
}

fn gear_toggle_btn(ui: &mut egui::Ui, open: bool) -> (Rect, bool) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();

    let bg = if open {
        theme::BG_OVERLAY_BTN_ON
    } else if hovered {
        theme::BG_OVERLAY_BTN_HOVER
    } else {
        Color32::TRANSPARENT
    };
    let fg = if open || hovered {
        Color32::WHITE
    } else {
        Color32::from_rgb(212, 212, 216)
    };

    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), bg);
    }
    if open {
        paint_active_vermilion_bar(p, rect);
    }
    paint_gear_icon(p, rect.center(), fg);

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let clicked = resp.on_hover_text("Recording settings").clicked();
    (rect, clicked)
}

fn popover_chip(ui: &mut egui::Ui, label: &str, active: bool) -> bool {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(11.5), Color32::PLACEHOLDER);
    let pad_x = 9.0;
    let width = galley.size().x + pad_x * 2.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();

    let (bg, border, fg) = if active {
        (theme::BG_PILL_ACTIVE, theme::BORDER_HIGHLIGHT, theme::TEXT_PRIMARY)
    } else if hovered {
        (theme::BG_PILL_HOVER, theme::BORDER_SUBTLE, theme::TEXT_SECONDARY)
    } else {
        (theme::BG_PILL, theme::BORDER_HAIRLINE, theme::TEXT_TERTIARY)
    };
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS_SM), bg);
    p.rect_stroke(
        rect,
        CornerRadius::same(theme::RADIUS_SM),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    p.galley(
        Pos2::new(rect.left() + pad_x, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn vermilion_record_cta(
    ui: &mut egui::Ui,
    label: &str,
    tooltip: &str,
    mon_logical: Option<Rect>,
) -> bool {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(13.0), Color32::PLACEHOLDER);
    let pad_x = 13.0;
    let dot_w = 8.0;
    let gap = 7.0;
    let width = pad_x * 2.0 + dot_w + gap + galley.size().x;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    let hovered = resp.hovered();
    let down = resp.is_pointer_button_down_on();

    let fill = if down {
        Color32::from_rgb(218, 56, 30)
    } else if hovered {
        Color32::from_rgb(255, 96, 68)
    } else {
        theme::ACCENT_PICK
    };
    let fg = Color32::WHITE;

    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), fill);
    p.circle_filled(
        Pos2::new(rect.left() + pad_x + dot_w * 0.5, rect.center().y),
        3.6,
        fg,
    );
    p.galley(
        Pos2::new(
            rect.left() + pad_x + dot_w + gap,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        fg,
    );

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    show_anchored_tooltip(ui, rect, &resp, tooltip, mon_logical);
    resp.clicked()
}

fn paint_active_vermilion_bar(painter: &egui::Painter, rect: Rect) {
    let bar = Rect::from_min_size(
        Pos2::new(rect.center().x - 7.0, rect.bottom() - 6.0),
        Vec2::new(14.0, 3.0),
    );
    painter.rect_filled(bar, CornerRadius::same(2), theme::ACCENT_PICK);
}

fn square_icon_btn(
    ui: &mut egui::Ui,
    active: bool,
    enabled: bool,
    tooltip: &str,
    paint_icon: fn(&egui::Painter, Pos2, Color32),
) -> bool {
    square_icon_btn_ex(ui, active, enabled, tooltip, paint_icon, None)
}

fn square_icon_btn_ex(
    ui: &mut egui::Ui,
    active: bool,
    enabled: bool,
    tooltip: &str,
    paint_icon: fn(&egui::Painter, Pos2, Color32),
    mon_logical: Option<Rect>,
) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(36.0), sense);
    let hovered = enabled && response.hovered();

    let bg = if active {
        theme::BG_OVERLAY_BTN_ON
    } else if hovered {
        theme::BG_OVERLAY_BTN_HOVER
    } else {
        Color32::TRANSPARENT
    };
    let fg = if !enabled {
        theme::TEXT_DISABLED
    } else if active || hovered {
        Color32::WHITE
    } else {
        Color32::from_rgb(212, 212, 216) // #D4D4D8
    };

    let p = ui.painter();
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), bg);
    }
    if active {
        paint_active_vermilion_bar(p, rect);
    }
    paint_icon(p, rect.center(), fg);

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    show_anchored_tooltip(ui, rect, &response, tooltip, mon_logical);
    response.clicked() && enabled
}

fn labeled_action_btn(
    ui: &mut egui::Ui,
    label: &str,
    primary: bool,
    tooltip: &str,
    paint_icon: fn(&egui::Painter, Pos2, Color32),
) -> bool {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(13.0), Color32::PLACEHOLDER);
    let pad_x = 12.0;
    let icon_w = 16.0;
    let gap = 8.0;
    let width = pad_x * 2.0 + icon_w + gap + galley.size().x;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    let hovered = response.hovered();
    let down = response.is_pointer_button_down_on();

    let (bg, fg) = if primary {
        let fill = if down {
            theme::CTA_FILL_ACTIVE
        } else if hovered {
            theme::CTA_FILL_HOVER
        } else {
            theme::CTA_FILL
        };
        (fill, theme::CTA_INK)
    } else {
        let fill = if down {
            theme::BG_OVERLAY_BTN_ON
        } else if hovered {
            theme::BG_OVERLAY_BTN_HOVER
        } else {
            Color32::TRANSPARENT
        };
        (fill, if hovered { Color32::WHITE } else { theme::TEXT_SECONDARY })
    };

    let p = ui.painter();
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), bg);
    }
    paint_icon(p, Pos2::new(rect.left() + pad_x + icon_w * 0.5, rect.center().y), fg);
    p.galley(
        Pos2::new(rect.left() + pad_x + icon_w + gap, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response.on_hover_text(tooltip).clicked()
}

fn swatch_trigger_btn(ui: &mut egui::Ui, rgba: [u8; 4], open: bool) -> (Rect, bool) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if open {
        p.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_MD),
            theme::BG_OVERLAY_BTN_ON,
        );
        paint_active_vermilion_bar(p, rect);
    } else if hovered {
        p.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_MD),
            theme::BG_OVERLAY_BTN_HOVER,
        );
    }
    let c = rect.center();
    // Smooth concentric swatch ring proportionate to 16px toolbar icons
    let outer_ring = if hovered || open {
        Color32::from_rgba_unmultiplied(255, 255, 255, 190)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 115)
    };
    p.circle_filled(c, 9.6, outer_ring);
    p.circle_filled(c, 8.4, Color32::from_rgb(22, 22, 27));
    p.circle_filled(c, 6.8, rgba_to_c32(rgba));
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let clicked = resp.on_hover_text("Color & stroke size").clicked();
    (rect, clicked)
}

fn color_swatch_dot(ui: &mut egui::Ui, rgba: [u8; 4], selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    let p = ui.painter();
    let c = rect.center();
    if selected {
        p.circle_filled(c, 10.2, Color32::WHITE);
        p.circle_filled(c, 8.8, Color32::from_rgb(22, 22, 27));
    } else if resp.hovered() {
        p.circle_filled(c, 9.8, Color32::from_rgba_unmultiplied(255, 255, 255, 145));
        p.circle_filled(c, 8.6, Color32::from_rgb(22, 22, 27));
    }
    p.circle_filled(c, 7.2, rgba_to_c32(rgba));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn toolbar_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(9.0, 20.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.center().x, rect.top()),
            Pos2::new(rect.center().x, rect.bottom()),
        ],
        Stroke::new(1.0, theme::BORDER_SUBTLE),
    );
}

// ---------- Crisp 18x18 vector icons matching mock2.html SVG geometry ----------

pub(crate) fn paint_area_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    let b = Rect::from_center_size(c, Vec2::splat(13.0));
    let arm = 3.5;
    p.line_segment([b.left_top(), b.left_top() + Vec2::new(arm, 0.0)], s);
    p.line_segment([b.left_top(), b.left_top() + Vec2::new(0.0, arm)], s);
    p.line_segment([b.right_top(), b.right_top() + Vec2::new(-arm, 0.0)], s);
    p.line_segment([b.right_top(), b.right_top() + Vec2::new(0.0, arm)], s);
    p.line_segment([b.left_bottom(), b.left_bottom() + Vec2::new(arm, 0.0)], s);
    p.line_segment([b.left_bottom(), b.left_bottom() + Vec2::new(0.0, -arm)], s);
    p.line_segment([b.right_bottom(), b.right_bottom() + Vec2::new(-arm, 0.0)], s);
    p.line_segment([b.right_bottom(), b.right_bottom() + Vec2::new(0.0, -arm)], s);
}

fn paint_window_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    let b = Rect::from_center_size(c, Vec2::new(14.0, 12.0));
    p.rect_stroke(b, CornerRadius::same(2), s, StrokeKind::Middle);
    let y = b.top() + 3.8;
    p.line_segment([Pos2::new(b.left(), y), Pos2::new(b.right(), y)], s);
}

fn paint_monitor_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    let b = Rect::from_center_size(c + Vec2::new(0.0, -1.5), Vec2::new(14.0, 9.5));
    p.rect_stroke(b, CornerRadius::same(2), s, StrokeKind::Middle);
    p.line_segment([Pos2::new(c.x, b.bottom()), Pos2::new(c.x, b.bottom() + 3.0)], s);
    p.line_segment(
        [
            Pos2::new(c.x - 3.5, b.bottom() + 3.0),
            Pos2::new(c.x + 3.5, b.bottom() + 3.0),
        ],
        s,
    );
}

fn paint_all_displays_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let r1 = Rect::from_center_size(c + Vec2::new(-2.8, -1.8), Vec2::new(9.0, 6.8));
    let r2 = Rect::from_center_size(c + Vec2::new(2.8, 1.8), Vec2::new(9.0, 6.8));
    p.rect_stroke(r1, CornerRadius::same(1), s, StrokeKind::Middle);
    p.rect_filled(r2, CornerRadius::same(1), theme::BG_OVERLAY_BAR);
    p.rect_stroke(r2, CornerRadius::same(1), s, StrokeKind::Middle);
}

fn paint_stopwatch_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let body = c + Vec2::new(0.0, 1.0);
    p.circle_stroke(body, 6.0, s);
    p.line_segment([body, body + Vec2::new(0.0, -3.2)], s);
    p.line_segment([body, body + Vec2::new(2.2, 1.8)], s);
    p.line_segment(
        [
            Pos2::new(c.x - 2.4, c.y - 7.0),
            Pos2::new(c.x + 2.4, c.y - 7.0),
        ],
        s,
    );
}

pub(crate) fn paint_close_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    let r = 4.6;
    p.line_segment([Pos2::new(c.x - r, c.y - r), Pos2::new(c.x + r, c.y + r)], s);
    p.line_segment([Pos2::new(c.x + r, c.y - r), Pos2::new(c.x - r, c.y + r)], s);
}

pub(crate) fn paint_pin_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    p.line_segment([Pos2::new(c.x - 3.2, c.y - 5.5), Pos2::new(c.x + 3.2, c.y - 5.5)], s);
    p.line_segment([Pos2::new(c.x - 2.3, c.y - 5.2), Pos2::new(c.x - 3.0, c.y + 0.5)], s);
    p.line_segment([Pos2::new(c.x + 2.3, c.y - 5.2), Pos2::new(c.x + 3.0, c.y + 0.5)], s);
    p.line_segment([Pos2::new(c.x - 4.6, c.y + 0.8), Pos2::new(c.x + 4.6, c.y + 0.8)], s);
    p.line_segment([Pos2::new(c.x, c.y + 1.0), Pos2::new(c.x, c.y + 6.2)], s);
}

pub(crate) fn paint_download_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    p.line_segment([Pos2::new(c.x, c.y - 6.0), Pos2::new(c.x, c.y + 2.2)], s);
    p.line_segment([Pos2::new(c.x - 3.8, c.y - 1.5), Pos2::new(c.x, c.y + 2.5)], s);
    p.line_segment([Pos2::new(c.x + 3.8, c.y - 1.5), Pos2::new(c.x, c.y + 2.5)], s);
    p.line_segment([Pos2::new(c.x - 5.5, c.y + 6.0), Pos2::new(c.x + 5.5, c.y + 6.0)], s);
}

fn paint_text_scan_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    paint_area_icon(p, c, fg);
    let s = Stroke::new(1.4, fg);
    p.line_segment([Pos2::new(c.x - 3.2, c.y - 1.5), Pos2::new(c.x + 3.2, c.y - 1.5)], s);
    p.line_segment([Pos2::new(c.x - 3.2, c.y + 1.8), Pos2::new(c.x + 1.4, c.y + 1.8)], s);
}

fn paint_translate_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.4, fg);
    // Stylized CJK glyph left + A right
    p.line_segment([Pos2::new(c.x - 6.5, c.y - 4.0), Pos2::new(c.x - 0.5, c.y - 4.0)], s);
    p.line_segment([Pos2::new(c.x - 3.5, c.y - 6.0), Pos2::new(c.x - 3.5, c.y - 4.0)], s);
    p.line_segment([Pos2::new(c.x - 5.2, c.y - 3.8), Pos2::new(c.x - 1.2, c.y + 1.8)], s);
    p.line_segment([Pos2::new(c.x - 1.8, c.y - 3.8), Pos2::new(c.x - 5.8, c.y + 1.8)], s);
    // Right 'A'
    p.line_segment([Pos2::new(c.x + 0.5, c.y + 6.0), Pos2::new(c.x + 3.5, c.y - 1.0)], s);
    p.line_segment([Pos2::new(c.x + 6.5, c.y + 6.0), Pos2::new(c.x + 3.5, c.y - 1.0)], s);
    p.line_segment([Pos2::new(c.x + 1.6, c.y + 3.6), Pos2::new(c.x + 5.4, c.y + 3.6)], s);
}

fn paint_sparkle_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let r = 6.2;
    let m = 1.8;
    let pts = [
        Pos2::new(c.x, c.y - r),
        Pos2::new(c.x + m, c.y - m),
        Pos2::new(c.x + r, c.y),
        Pos2::new(c.x + m, c.y + m),
        Pos2::new(c.x, c.y + r),
        Pos2::new(c.x - m, c.y + m),
        Pos2::new(c.x - r, c.y),
        Pos2::new(c.x - m, c.y - m),
    ];
    for i in 0..pts.len() {
        p.line_segment([pts[i], pts[(i + 1) % pts.len()]], s);
    }
}

pub(crate) fn paint_ask_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let bubble = Rect::from_center_size(c + Vec2::new(0.0, -1.0), Vec2::new(12.5, 9.5));
    p.rect_stroke(bubble, CornerRadius::same(3), s, StrokeKind::Middle);
    p.line_segment(
        [
            Pos2::new(c.x - 2.6, bubble.bottom()),
            Pos2::new(c.x - 4.2, bubble.bottom() + 2.8),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 4.2, bubble.bottom() + 2.8),
            Pos2::new(c.x + 0.4, bubble.bottom()),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 3.0, c.y - 1.0),
            Pos2::new(c.x + 3.0, c.y - 1.0),
        ],
        Stroke::new(1.3, fg),
    );
}

pub(crate) fn paint_copy_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let front = Rect::from_center_size(c + Vec2::new(1.6, 1.6), Vec2::splat(9.0));
    p.rect_stroke(front, CornerRadius::same(2), s, StrokeKind::Middle);
    // Back overlapping sheet top + left edges
    let back = Rect::from_center_size(c + Vec2::new(-1.8, -1.8), Vec2::splat(9.0));
    p.line_segment([back.left_top(), Pos2::new(back.right(), back.top())], s);
    p.line_segment([back.left_top(), Pos2::new(back.left(), back.bottom())], s);
    p.line_segment(
        [
            Pos2::new(back.left(), back.bottom()),
            Pos2::new(front.left(), back.bottom()),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(back.right(), back.top()),
            Pos2::new(back.right(), front.top()),
        ],
        s,
    );
}

fn paint_rect_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let b = Rect::from_center_size(c, Vec2::new(13.0, 9.5));
    p.rect_stroke(b, CornerRadius::same(2), Stroke::new(1.6, fg), StrokeKind::Middle);
}

fn paint_arrow_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.7, fg);
    let a = c + Vec2::new(-5.0, 5.0);
    let b = c + Vec2::new(5.0, -5.0);
    p.line_segment([a, b], s);
    p.line_segment([b, b + Vec2::new(-5.8, 0.0)], s);
    p.line_segment([b, b + Vec2::new(0.0, 5.8)], s);
}

fn paint_pen_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    let pts = [
        c + Vec2::new(-6.2, 4.2),
        c + Vec2::new(-2.4, -2.6),
        c + Vec2::new(1.4, 2.2),
        c + Vec2::new(6.2, -4.0),
    ];
    for w in pts.windows(2) {
        p.line_segment([w[0], w[1]], s);
    }
}

pub(crate) fn paint_highlight_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    // Clean angled chisel highlighter outline matching mock2.html
    let pts = [
        c + Vec2::new(1.5, -6.0),
        c + Vec2::new(5.8, -1.7),
        c + Vec2::new(-1.8, 5.8),
        c + Vec2::new(-5.8, 5.8),
        c + Vec2::new(-5.8, 1.8),
    ];
    for i in 0..pts.len() {
        p.line_segment([pts[i], pts[(i + 1) % pts.len()]], s);
    }
}

fn paint_mosaic_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let b = Rect::from_center_size(c, Vec2::splat(13.0));
    p.rect_stroke(b, CornerRadius::same(2), s, StrokeKind::Middle);
    // Dotted inner cross representing pixel grid
    for step in [-3.0f32, 0.0, 3.0] {
        p.circle_filled(Pos2::new(c.x + step, c.y), 0.9, fg);
        p.circle_filled(Pos2::new(c.x, c.y + step), 0.9, fg);
    }
}

fn paint_text_tool_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    p.line_segment([Pos2::new(c.x - 5.2, c.y - 5.5), Pos2::new(c.x + 5.2, c.y - 5.5)], s);
    p.line_segment([Pos2::new(c.x, c.y - 5.5), Pos2::new(c.x, c.y + 5.8)], s);
    p.line_segment([Pos2::new(c.x - 2.6, c.y + 5.8), Pos2::new(c.x + 2.6, c.y + 5.8)], s);
}

fn paint_undo_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    p.line_segment([c + Vec2::new(-5.5, -1.5), c + Vec2::new(2.5, -1.5)], s);
    p.line_segment([c + Vec2::new(-5.5, -1.5), c + Vec2::new(-2.0, -5.0)], s);
    p.line_segment([c + Vec2::new(-5.5, -1.5), c + Vec2::new(-2.0, 2.0)], s);
    p.line_segment([c + Vec2::new(2.5, -1.5), c + Vec2::new(5.2, 0.8)], s);
    p.line_segment([c + Vec2::new(5.2, 0.8), c + Vec2::new(5.2, 3.5)], s);
    p.line_segment([c + Vec2::new(5.2, 3.5), c + Vec2::new(2.2, 5.2)], s);
    p.line_segment([c + Vec2::new(2.2, 5.2), c + Vec2::new(-0.5, 5.2)], s);
}

fn paint_redo_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.6, fg);
    p.line_segment([c + Vec2::new(5.5, -1.5), c + Vec2::new(-2.5, -1.5)], s);
    p.line_segment([c + Vec2::new(5.5, -1.5), c + Vec2::new(2.0, -5.0)], s);
    p.line_segment([c + Vec2::new(5.5, -1.5), c + Vec2::new(2.0, 2.0)], s);
    p.line_segment([c + Vec2::new(-2.5, -1.5), c + Vec2::new(-5.2, 0.8)], s);
    p.line_segment([c + Vec2::new(-5.2, 0.8), c + Vec2::new(-5.2, 3.5)], s);
    p.line_segment([c + Vec2::new(-5.2, 3.5), c + Vec2::new(-2.2, 5.2)], s);
    p.line_segment([c + Vec2::new(-2.2, 5.2), c + Vec2::new(0.5, 5.2)], s);
}

pub(crate) fn paint_camera_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let body = Rect::from_center_size(c + Vec2::new(0.0, 1.0), Vec2::new(14.0, 9.5));
    p.rect_stroke(body, CornerRadius::same(2), s, StrokeKind::Middle);
    // Top viewfinder bump
    p.line_segment(
        [
            Pos2::new(c.x - 3.6, body.top()),
            Pos2::new(c.x - 2.3, body.top() - 2.4),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x - 2.3, body.top() - 2.4),
            Pos2::new(c.x + 2.3, body.top() - 2.4),
        ],
        s,
    );
    p.line_segment(
        [
            Pos2::new(c.x + 2.3, body.top() - 2.4),
            Pos2::new(c.x + 3.6, body.top()),
        ],
        s,
    );
    p.circle_stroke(body.center(), 2.6, s);
}

pub(crate) fn paint_video_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let body = Rect::from_center_size(c + Vec2::new(-2.0, 0.0), Vec2::new(9.5, 8.8));
    p.rect_stroke(body, CornerRadius::same(2), s, StrokeKind::Middle);
    let tip_top = Pos2::new(body.right() + 4.2, c.y - 3.2);
    let tip_bot = Pos2::new(body.right() + 4.2, c.y + 3.2);
    p.line_segment([Pos2::new(body.right(), c.y - 1.5), tip_top], s);
    p.line_segment([tip_top, tip_bot], s);
    p.line_segment([tip_bot, Pos2::new(body.right(), c.y + 1.5)], s);
}

pub(crate) fn paint_speaker_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    // Speaker body + cone
    let pts = [
        c + Vec2::new(-6.0, -2.2),
        c + Vec2::new(-3.2, -2.2),
        c + Vec2::new(0.2, -5.0),
        c + Vec2::new(0.2, 5.0),
        c + Vec2::new(-3.2, 2.2),
        c + Vec2::new(-6.0, 2.2),
    ];
    for i in 0..pts.len() {
        p.line_segment([pts[i], pts[(i + 1) % pts.len()]], s);
    }
    // Two sound wave arcs
    for (r, dy) in [(3.0f32, 2.4f32), (5.5f32, 4.4f32)] {
        let a = c + Vec2::new(r * 0.85, -dy);
        let m = c + Vec2::new(r * 1.15, 0.0);
        let b = c + Vec2::new(r * 0.85, dy);
        p.line_segment([a, m], s);
        p.line_segment([m, b], s);
    }
}

pub(crate) fn paint_speaker_muted_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let pts = [
        c + Vec2::new(-6.0, -2.2),
        c + Vec2::new(-3.2, -2.2),
        c + Vec2::new(0.2, -5.0),
        c + Vec2::new(0.2, 5.0),
        c + Vec2::new(-3.2, 2.2),
        c + Vec2::new(-6.0, 2.2),
    ];
    for i in 0..pts.len() {
        p.line_segment([pts[i], pts[(i + 1) % pts.len()]], s);
    }
    // Small X for muted
    p.line_segment([c + Vec2::new(2.4, -2.2), c + Vec2::new(6.2, 2.2)], s);
    p.line_segment([c + Vec2::new(6.2, -2.2), c + Vec2::new(2.4, 2.2)], s);
}

pub(crate) fn paint_mic_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    let capsule = Rect::from_center_size(c + Vec2::new(0.0, -2.2), Vec2::new(4.8, 7.6));
    p.rect_stroke(capsule, CornerRadius::same(3), s, StrokeKind::Middle);
    // U-cradle
    let cradle_l = c + Vec2::new(-4.8, -1.0);
    let cradle_bl = c + Vec2::new(-4.4, 2.2);
    let cradle_bm = c + Vec2::new(0.0, 3.8);
    let cradle_br = c + Vec2::new(4.4, 2.2);
    let cradle_r = c + Vec2::new(4.8, -1.0);
    p.line_segment([cradle_l, cradle_bl], s);
    p.line_segment([cradle_bl, cradle_bm], s);
    p.line_segment([cradle_bm, cradle_br], s);
    p.line_segment([cradle_br, cradle_r], s);
    // Stand stem + base
    p.line_segment([cradle_bm, c + Vec2::new(0.0, 6.2)], s);
    p.line_segment([c + Vec2::new(-2.8, 6.2), c + Vec2::new(2.8, 6.2)], s);
}

pub(crate) fn paint_mic_muted_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    paint_mic_icon(p, c, fg);
    let slash = Stroke::new(1.6, fg);
    p.line_segment([c + Vec2::new(-5.8, -5.8), c + Vec2::new(5.8, 5.8)], slash);
}

pub(crate) fn paint_gear_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let s = Stroke::new(1.5, fg);
    p.circle_stroke(c, 4.4, s);
    p.circle_stroke(c, 1.8, s);
    for i in 0..8 {
        let angle = i as f32 * std::f32::consts::FRAC_PI_4;
        let dir = Vec2::new(angle.cos(), angle.sin());
        p.line_segment([c + dir * 4.4, c + dir * 6.5], s);
    }
}

pub(crate) fn paint_pause_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let left = Rect::from_center_size(c + Vec2::new(-2.8, 0.0), Vec2::new(2.6, 10.0));
    let right = Rect::from_center_size(c + Vec2::new(2.8, 0.0), Vec2::new(2.6, 10.0));
    p.rect_filled(left, CornerRadius::same(1), fg);
    p.rect_filled(right, CornerRadius::same(1), fg);
}

pub(crate) fn paint_play_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let pts = vec![
        c + Vec2::new(-3.2, -5.0),
        c + Vec2::new(4.8, 0.0),
        c + Vec2::new(-3.2, 5.0),
    ];
    p.add(egui::Shape::convex_polygon(pts, fg, Stroke::NONE));
}

pub(crate) fn paint_stop_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    let b = Rect::from_center_size(c, Vec2::splat(8.5));
    p.rect_filled(b, CornerRadius::same(2), fg);
}

// ---------- Overlay backdrop, spotlight, and dimension tags ----------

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

/// Paints the v2 `.spot` window/display spotlight: soft vermilion halo + 2px border.
/// Uses inset square strokes whenever `target_log` touches the canvas edges so Full Screen
/// and maximized-window frames are never clipped off-screen.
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

/// Paints the v2 `.tag` window badge `8px` above `target_log.top()`, aligned to `target_log.left()`:
/// `[ 20×20 app monogram ] App Name   760 × 283`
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

    painter.rect_filled(tag, CornerRadius::same(theme::RADIUS_MD), theme::BG_OVERLAY_BAR);
    painter.rect_stroke(
        tag,
        CornerRadius::same(theme::RADIUS_MD),
        Stroke::new(1.0, theme::BORDER_SUBTLE),
        StrokeKind::Inside,
    );

    let icon_rect = Rect::from_min_size(Pos2::new(tag.left() + 4.0, tag.top() + 4.0), Vec2::splat(20.0));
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

/// Paints the v2 selection size tag (`28px` tall, `8px` above selection, left-aligned with selection).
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

    painter.rect_filled(tag, CornerRadius::same(theme::RADIUS_MD), theme::BG_OVERLAY_BAR);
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
    // Common Windows titles look like "file.rs - workspace - Visual Studio Code"; keep the app name cleanly if concise.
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
    let hash = app_name
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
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
