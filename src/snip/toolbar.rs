pub(crate) use super::icons::*;
use crate::record::{RecordQuality, RecordSettings};
use crate::snip::annotate::{AnnotationTool, PALETTE, StrokeSize, rgba_to_c32};
use crate::snip::state::{CaptureShape, OverlayIntent, SnipCommand};
use crate::ui::theme;
use egui::{
    Color32, CornerRadius, CursorIcon, FontId, Frame, Margin, Pos2, Rect, Sense, Shadow, Stroke,
    StrokeKind, Vec2,
};

type Icon = fn(&egui::Painter, Pos2, Color32);

const SURFACE: Color32 = theme::BG_WINDOW;
const SEG_TRACK: Color32 = theme::BG_SEGMENT_TRACK;
const SEG_ON: Color32 = theme::BG_PILL_ACTIVE;
const ACCENT: Color32 = theme::ACCENT_PICK;
const ACCENT_HOVER: Color32 = Color32::from_rgb(255, 99, 71); // #ff6347
const ACCENT_DOWN: Color32 = Color32::from_rgb(224, 62, 34);
const PRIMARY_BG: Color32 = theme::CTA_FILL;
const PRIMARY_FG: Color32 = theme::CTA_INK;
const PRIMARY_KBD_ICON: Color32 = Color32::from_rgb(82, 82, 91); // #52525b
const PRIMARY_KBD_BORDER: Color32 = Color32::from_rgb(212, 212, 216); // #d4d4d8
const RECORD_KBD_ICON: Color32 = Color32::from_rgb(255, 217, 209); // #ffd9d1
const RECORD_KBD_BORDER: Color32 = Color32::from_rgba_premultiplied(89, 89, 89, 89);
const BTN_FG: Color32 = Color32::from_rgb(212, 212, 216); // #d4d4d8
const MUTED_FG: Color32 = theme::TEXT_TERTIARY;
const HOVER_TEXT: Color32 = Color32::from_rgb(244, 244, 245); // #f4f4f5
const DISABLED_FG: Color32 = theme::TEXT_DISABLED;
const HOVER_BG: Color32 = theme::BG_OVERLAY_BTN_HOVER;
const ON_BG: Color32 = theme::BG_OVERLAY_BTN_ON;
const HAIRLINE: Color32 = theme::BORDER_SUBTLE;
const SEG_BORDER: Color32 = Color32::from_rgba_premultiplied(13, 13, 13, 13); // .05
const SEG_TOP_HIGHLIGHT: Color32 = theme::BORDER_HAIRLINE;
const SEP_COLOR: Color32 = Color32::from_rgba_premultiplied(26, 26, 26, 26); // .10
const ROW_DIVIDER: Color32 = theme::BORDER_HAIRLINE;
const SWATCH_RING: Color32 = Color32::from_rgba_premultiplied(97, 97, 97, 97); // .38
const SWITCH_OFF_BG: Color32 = Color32::from_rgb(63, 63, 70); // #3f3f46
const SWITCH_ON_BG: Color32 = theme::CTA_FILL;
const SWITCH_ON_KNOB: Color32 = Color32::from_rgb(24, 24, 27); // #18181b
const BAR_RADIUS: u8 = 12;
const BTN_RADIUS: u8 = 8;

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
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionsBarEvent {
    Command(SnipCommand),
}

fn surface_frame(inner_margin: Margin) -> Frame {
    Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, HAIRLINE))
        .corner_radius(CornerRadius::same(BAR_RADIUS))
        .inner_margin(inner_margin)
        .shadow(Shadow {
            offset: [0, 10],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(128),
        })
}

fn bar_row(ui: &mut egui::Ui, spacing: f32, content: impl FnOnce(&mut egui::Ui)) {
    surface_frame(Margin::same(3)).show(ui, |ui| {
        ui.spacing_mut().interact_size.y = 32.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(spacing, 0.0);
            content(ui);
        });
    });
}

/// Top-center mode bar (`40px` tall) matching Reticle-Design-Preview.html `topBar(recording)`.
/// Returns `(event, sliders_button_rect)` so the recording settings popover anchors below/above it.
pub fn render_capture_mode_bar(
    ui: &mut egui::Ui,
    intent: OverlayIntent,
    active_shape: CaptureShape,
    monitor_count: usize,
    record_settings: &RecordSettings,
    record_settings_open: bool,
    mon_canvas: Option<Rect>,
) -> (Option<ModeBarEvent>, Option<Rect>) {
    let recording = intent == OverlayIntent::Record;
    let mut event = None;
    let mut sliders_rect = None;

    bar_row(ui, 2.0, |ui| {
        if let Some(next_intent) = intent_switcher(ui, intent, mon_canvas) {
            event = Some(ModeBarEvent::SetIntent(next_intent));
        }

        toolbar_divider_v(ui);

        if let Some(shape_ev) =
            shape_switcher(ui, active_shape, recording, monitor_count, mon_canvas)
        {
            event = Some(shape_ev);
        }

        toolbar_divider_v(ui);

        if recording {
            if icon_btn(
                ui,
                if record_settings.system_audio {
                    paint_speaker_icon
                } else {
                    paint_speaker_muted_icon
                },
                if record_settings.system_audio {
                    "System audio: on"
                } else {
                    "System audio: off"
                },
                record_settings.system_audio,
                true,
                None,
                mon_canvas,
            ) {
                event = Some(ModeBarEvent::ToggleSystemAudio);
            }
            if icon_btn(
                ui,
                if record_settings.mic {
                    paint_mic_icon
                } else {
                    paint_mic_muted_icon
                },
                if record_settings.mic {
                    "Microphone: on"
                } else {
                    "Microphone: off"
                },
                record_settings.mic,
                true,
                None,
                mon_canvas,
            ) {
                event = Some(ModeBarEvent::ToggleMic);
            }
            toolbar_divider_v(ui);

            let secs = record_settings.countdown_secs;
            let delay_label = (secs > 0).then(|| format!("{secs}s"));
            let delay_tip = match secs {
                0 => "Delay: off — click to cycle (3s / 5s)",
                3 => "Delay: 3s — click to cycle (5s / off)",
                5 => "Delay: 5s — click to cycle (off / 3s)",
                _ => "Delay: custom — click to cycle",
            };
            if icon_btn(
                ui,
                paint_stopwatch_icon,
                delay_tip,
                secs > 0,
                true,
                delay_label.as_deref(),
                mon_canvas,
            ) {
                event = Some(ModeBarEvent::CycleRecordCountdown);
            }

            let (s_rect, clicked) = icon_btn_rect(
                ui,
                paint_sliders_icon,
                "Recording settings",
                record_settings_open,
                true,
                None,
                mon_canvas,
            );
            sliders_rect = Some(s_rect);
            if clicked {
                event = Some(ModeBarEvent::ToggleRecordSettingsPopover);
            }
        } else if icon_btn(
            ui,
            paint_stopwatch_icon,
            "Capture after 3s delay",
            false,
            true,
            None,
            mon_canvas,
        ) {
            event = Some(ModeBarEvent::DelayRecapture);
        }

        toolbar_divider_v(ui);

        if icon_btn(
            ui,
            paint_close_icon,
            "Close (Esc)",
            false,
            true,
            None,
            mon_canvas,
        ) {
            event = Some(ModeBarEvent::Cancel);
        }
    });

    (event, sliders_rect)
}

/// Recording settings popover (`264px` wide) matching preview `.pop.settings`.
pub fn render_record_settings_popover(
    ui: &mut egui::Ui,
    settings: &RecordSettings,
    mon_canvas: Option<Rect>,
) -> Option<RecordSettingsPopoverEvent> {
    let mut event = None;
    surface_frame(Margin::symmetric(15, 3)).show(ui, |ui| {
        ui.set_width(232.0); // 232 + 16*2 = 264px total
        ui.spacing_mut().item_spacing = Vec2::ZERO;

        let (hdr_rect, _) = ui.allocate_exact_size(Vec2::new(232.0, 34.0), Sense::hover());
        let hdr_galley = ui.painter().layout_no_wrap(
            "Recording settings".to_string(),
            FontId::proportional(13.0),
            PRIMARY_BG,
        );
        ui.painter().galley(
            Pos2::new(
                hdr_rect.left(),
                hdr_rect.center().y - hdr_galley.size().y * 0.5,
            ),
            hdr_galley,
            PRIMARY_BG,
        );

        settings_row(ui, "Quality", |ui| {
            let picked = seg_sm(
                ui,
                &[
                    ("Share", settings.quality == RecordQuality::Share),
                    ("Native", settings.quality == RecordQuality::Full),
                ],
            );
            if (picked == Some(0) && settings.quality != RecordQuality::Share)
                || (picked == Some(1) && settings.quality != RecordQuality::Full)
            {
                event = Some(RecordSettingsPopoverEvent::Quality);
            }
        });

        settings_row(ui, "Frame rate", |ui| {
            let picked = seg_sm(
                ui,
                &[
                    ("30 fps", settings.fps == 30),
                    ("60 fps", settings.fps == 60),
                ],
            );
            if (picked == Some(0) && settings.fps != 30)
                || (picked == Some(1) && settings.fps != 60)
            {
                event = Some(RecordSettingsPopoverEvent::Fps);
            }
        });

        settings_row(ui, "Show cursor", |ui| {
            if pill_switch(ui, settings.capture_cursor, "Show cursor", mon_canvas) {
                event = Some(RecordSettingsPopoverEvent::Cursor);
            }
        });

        settings_row(ui, "Copy file when done", |ui| {
            if pill_switch(ui, settings.auto_copy, "Copy file when done", mon_canvas) {
                event = Some(RecordSettingsPopoverEvent::AutoCopy);
            }
        });
    });
    event
}

/// Compact Record setup bar matching preview `recordView` setup: `Cancel` + `Start recording`.
pub fn render_record_confirm_bar(ui: &mut egui::Ui, mon_logical: Rect) -> Option<RecordBarEvent> {
    let mut event = None;
    let tip_bounds = Some(mon_logical);

    bar_row(ui, 2.0, |ui| {
        if plain_btn(ui, "Cancel", "Cancel (Esc)", tip_bounds) {
            event = Some(RecordBarEvent::Cancel);
        }
        if record_primary_btn(ui, "Start recording", "Start recording (Enter)", tip_bounds) {
            event = Some(RecordBarEvent::StartRecord);
        }
    });
    event
}

/// Bottom capture actions bar matching preview `captureView` `.bar.actions`.
/// `scroll_blocker` disables scrolling capture and becomes its tooltip.
pub fn render_actions_bar(
    ui: &mut egui::Ui,
    scroll_blocker: Option<&str>,
    mon_canvas: Option<Rect>,
) -> Option<ActionsBarEvent> {
    let mut ev = None;
    bar_row(ui, 2.0, |ui| {
        if icon_btn(
            ui,
            paint_pin_icon,
            "Pin to screen (P)",
            false,
            true,
            None,
            mon_canvas,
        ) {
            ev = Some(ActionsBarEvent::Command(SnipCommand::PinToScreen));
        }
        if icon_btn(
            ui,
            paint_download_icon,
            "Save as PNG (Ctrl+S)",
            false,
            true,
            None,
            mon_canvas,
        ) {
            ev = Some(ActionsBarEvent::Command(SnipCommand::SavePng));
        }
        if icon_btn(
            ui,
            paint_scroll_icon,
            scroll_blocker.unwrap_or("Scrolling capture (S)"),
            false,
            scroll_blocker.is_none(),
            Some("Scroll"),
            mon_canvas,
        ) {
            ev = Some(ActionsBarEvent::Command(SnipCommand::ScrollCapture));
        }

        toolbar_divider_v(ui);

        for (label, tip, icon, action) in [
            (
                "Text",
                "Extract text (O)",
                paint_text_scan_icon as Icon,
                SnipCommand::OcrCopy,
            ),
            (
                "Translate",
                "Translate (T)",
                paint_translate_icon,
                SnipCommand::Translate,
            ),
            (
                "Ask",
                "Ask about this (Q)",
                paint_ask_icon,
                SnipCommand::QuickAsk,
            ),
            (
                "Explain",
                "Explain (E)",
                paint_explain_icon,
                SnipCommand::ExplainCode,
            ),
        ] {
            if icon_btn(ui, icon, tip, false, true, Some(label), mon_canvas) {
                ev = Some(ActionsBarEvent::Command(action));
            }
        }

        toolbar_divider_v(ui);

        if primary_copy_btn(ui, "Copy", "Copy image (Enter)", mon_canvas) {
            ev = Some(ActionsBarEvent::Command(SnipCommand::CopyImage));
        }
    });
    ev
}

/// Vertical annotation rail (`.rail`), or horizontal flat fallback (`.rail.flat`) when height is tight.
/// Returns `(event, swatch_button_rect)`.
pub fn render_draw_tools_bar(
    ui: &mut egui::Ui,
    state: &DrawBarViewState,
    flat: bool,
    mon_canvas: Option<Rect>,
) -> (Option<DrawBarEvent>, Option<Rect>) {
    let mut event = None;
    let mut swatch_rect = None;

    surface_frame(Margin::same(3)).show(ui, |ui| {
        let mut draw_contents = |ui: &mut egui::Ui| {
            for (tool, tip, icon_fn) in [
                (
                    AnnotationTool::Rect,
                    "Rectangle (1)",
                    paint_rect_tool_icon as Icon,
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
                if icon_btn(
                    ui,
                    icon_fn,
                    tip,
                    state.active_tool == Some(tool),
                    true,
                    None,
                    mon_canvas,
                ) {
                    event = Some(DrawBarEvent::ToggleTool(tool));
                }
            }

            if flat {
                toolbar_divider_v(ui);
            } else {
                toolbar_divider_h(ui);
            }

            let (s_rect, clicked) =
                swatch_trigger_btn(ui, state.active_color, state.color_popover_open, mon_canvas);
            swatch_rect = Some(s_rect);
            if clicked {
                event = Some(DrawBarEvent::ToggleColorPopover);
            }

            if flat {
                toolbar_divider_v(ui);
            } else {
                toolbar_divider_h(ui);
            }

            if icon_btn(
                ui,
                paint_undo_icon,
                "Undo (Ctrl+Z)",
                false,
                state.can_undo,
                None,
                mon_canvas,
            ) {
                event = Some(DrawBarEvent::Undo);
            }
            if icon_btn(
                ui,
                paint_redo_icon,
                "Redo (Ctrl+Y)",
                false,
                state.can_redo,
                None,
                mon_canvas,
            ) {
                event = Some(DrawBarEvent::Redo);
            }
        };

        if flat {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
                draw_contents(ui);
            });
        } else {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(0.0, 2.0);
                draw_contents(ui);
            });
        }
    });

    (event, swatch_rect)
}

/// Ink color & stroke size popover (`.pop.colors`).
pub fn render_color_size_popover(
    ui: &mut egui::Ui,
    active_color: [u8; 4],
    stroke_size: StrokeSize,
    mon_canvas: Option<Rect>,
) -> Option<DrawBarEvent> {
    let mut event = None;
    bar_row(ui, 2.0, |ui| {
        for &col in &PALETTE {
            if color_swatch_dot(ui, col, active_color == col) {
                event = Some(DrawBarEvent::SelectColor(col));
            }
        }

        toolbar_divider_v(ui);

        for (size, tip, diam) in [
            (StrokeSize::Thin, "Thin stroke", 5.0f32),
            (StrokeSize::Medium, "Medium stroke", 6.0f32),
            (StrokeSize::Thick, "Thick stroke", 8.0f32),
        ] {
            let active = stroke_size == size;
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
            let hovered = resp.hovered();
            let p = ui.painter();
            if active {
                p.rect_filled(rect, CornerRadius::same(7), ON_BG);
            } else if hovered {
                p.rect_filled(rect, CornerRadius::same(7), HOVER_BG);
            }
            let dot_fg = if active { Color32::WHITE } else { MUTED_FG };
            p.circle_filled(rect.center(), diam * 0.5, dot_fg);
            if hovered {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            show_anchored_tooltip(ui, rect, &resp, tip, mon_canvas);
            if resp.clicked() {
                event = Some(DrawBarEvent::SelectSize(size));
            }
        }
    });
    event
}

fn seg_frame(ui: &mut egui::Ui, radius: u8, content: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(SEG_TRACK)
        .stroke(Stroke::new(1.0, SEG_BORDER))
        .corner_radius(CornerRadius::same(radius))
        .inner_margin(Margin::same(1))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = if radius == 8 { 24. } else { 28. };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
                content(ui);
            });
        });
}

fn intent_switcher(
    ui: &mut egui::Ui,
    intent: OverlayIntent,
    mon_canvas: Option<Rect>,
) -> Option<OverlayIntent> {
    let mut switched = None;
    seg_frame(ui, 10, |ui| {
        if seg_button(
            ui,
            Some(paint_camera_icon),
            Some("Capture"),
            "Screenshot",
            intent == OverlayIntent::Still,
            28.0,
            10.0,
            8,
            13.0,
            mon_canvas,
        ) && intent != OverlayIntent::Still
        {
            switched = Some(OverlayIntent::Still);
        }
        if seg_button(
            ui,
            Some(paint_video_icon),
            Some("Record"),
            "Screen recording (R)",
            intent == OverlayIntent::Record,
            28.0,
            10.0,
            8,
            13.0,
            mon_canvas,
        ) && intent != OverlayIntent::Record
        {
            switched = Some(OverlayIntent::Record);
        }
    });
    switched
}

fn shape_switcher(
    ui: &mut egui::Ui,
    active_shape: CaptureShape,
    recording: bool,
    monitor_count: usize,
    mon_canvas: Option<Rect>,
) -> Option<ModeBarEvent> {
    let mut event = None;
    let fullscreen_tip = if monitor_count > 1 {
        "Full screen — click a display (F · Tab)"
    } else {
        "Full screen (F · Tab)"
    };
    seg_frame(ui, 10, |ui| {
        for (shape, tip, icon) in [
            (
                CaptureShape::Area,
                "Select area (A · Tab)",
                paint_area_icon as Icon,
            ),
            (CaptureShape::Window, "Window (W · Tab)", paint_window_icon),
            (CaptureShape::FullScreen, fullscreen_tip, paint_monitor_icon),
        ] {
            if seg_icon_btn(ui, icon, tip, active_shape == shape, mon_canvas) {
                event = Some(ModeBarEvent::SelectShape(shape));
            }
        }
        if !recording
            && seg_icon_btn(
                ui,
                paint_all_displays_icon,
                if monitor_count > 1 {
                    "All displays (Tab)"
                } else {
                    "All displays"
                },
                active_shape == CaptureShape::AllDisplays,
                mon_canvas,
            )
        {
            event = Some(ModeBarEvent::CaptureAllDisplays);
        }
    });
    event
}

fn seg_icon_btn(
    ui: &mut egui::Ui,
    icon: Icon,
    tip: &str,
    selected: bool,
    mon_canvas: Option<Rect>,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, 28.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if selected {
        paint_seg_selected_bg(p, rect, 8);
    }
    let fg = if selected {
        Color32::WHITE
    } else if hovered {
        HOVER_TEXT
    } else {
        MUTED_FG
    };
    icon(p, rect.center(), fg);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    show_anchored_tooltip(ui, rect, &resp, tip, mon_canvas);
    resp.clicked()
}

#[allow(clippy::too_many_arguments)]
fn seg_button(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: Option<&str>,
    tip: &str,
    selected: bool,
    height: f32,
    pad_x: f32,
    radius: u8,
    font_size: f32,
    mon_canvas: Option<Rect>,
) -> bool {
    let galley = label.map(|txt| {
        ui.painter().layout_no_wrap(
            txt.to_string(),
            FontId::proportional(font_size),
            Color32::PLACEHOLDER,
        )
    });
    let icon_w = if icon.is_some() { 16.0 } else { 0.0 };
    let gap = if icon.is_some() && galley.is_some() {
        6.0
    } else {
        0.0
    };
    let text_w = galley.as_ref().map_or(0.0, |g| g.size().x);
    let width = pad_x * 2.0 + icon_w + gap + text_w;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();

    if selected {
        paint_seg_selected_bg(p, rect, radius);
    }
    let fg = if selected {
        Color32::WHITE
    } else if hovered {
        HOVER_TEXT
    } else {
        MUTED_FG
    };

    let mut x = rect.left() + pad_x;
    if let Some(paint_icon) = icon {
        paint_icon(p, Pos2::new(x + icon_w * 0.5, rect.center().y), fg);
        x += icon_w + gap;
    }
    if let Some(g) = galley {
        p.galley(Pos2::new(x, rect.center().y - g.size().y * 0.5), g, fg);
    }
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if !tip.is_empty() {
        show_anchored_tooltip(ui, rect, &resp, tip, mon_canvas);
    }
    resp.clicked()
}

fn paint_seg_selected_bg(p: &egui::Painter, rect: Rect, radius: u8) {
    p.rect_filled(
        rect.translate(Vec2::new(0.0, 1.0)),
        CornerRadius::same(radius),
        Color32::from_black_alpha(128),
    );
    p.rect_filled(rect, CornerRadius::same(radius), SEG_ON);
    p.rect_stroke(
        rect,
        CornerRadius::same(radius),
        Stroke::new(1.0, SEG_TOP_HIGHLIGHT),
        StrokeKind::Inside,
    );
}

// The settings row lays its controls out from the right edge.
fn seg_sm(ui: &mut egui::Ui, items: &[(&str, bool)]) -> Option<usize> {
    let mut picked = None;
    seg_frame(ui, 8, |ui| {
        for (idx, &(label, selected)) in items.iter().enumerate().rev() {
            if seg_button(
                ui,
                None,
                Some(label),
                "",
                selected,
                24.0,
                9.0,
                6,
                12.0,
                None,
            ) {
                picked = Some(idx);
            }
        }
    });
    picked
}

fn settings_row(ui: &mut egui::Ui, label: &str, control: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width().max(232.0);
    let top_y = ui.cursor().top();
    ui.painter().line_segment(
        [
            Pos2::new(ui.cursor().left(), top_y),
            Pos2::new(ui.cursor().left() + width, top_y),
        ],
        Stroke::new(1.0, ROW_DIVIDER),
    );
    ui.allocate_ui(Vec2::new(width, 40.0), |ui| {
        ui.horizontal_centered(|ui| {
            ui.set_height(40.0);
            ui.label(egui::RichText::new(label).size(13.0).color(BTN_FG));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
        });
    });
}

fn pill_switch(ui: &mut egui::Ui, on: bool, label: &str, mon_canvas: Option<Rect>) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(30.0, 18.0), Sense::click());
    let p = ui.painter();
    let track = if on { SWITCH_ON_BG } else { SWITCH_OFF_BG };
    let knob = if on { SWITCH_ON_KNOB } else { BTN_FG };
    p.rect_filled(rect, CornerRadius::same(9), track);
    let knob_x = if on {
        rect.right() - 9.0
    } else {
        rect.left() + 9.0
    };
    p.circle_filled(Pos2::new(knob_x, rect.center().y), 7.0, knob);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    show_anchored_tooltip(ui, rect, &resp, label, mon_canvas);
    resp.clicked()
}

fn show_anchored_tooltip(
    ui: &egui::Ui,
    btn_rect: Rect,
    resp: &egui::Response,
    tooltip: &str,
    mon_canvas: Option<Rect>,
) {
    let Some(mon) = mon_canvas else {
        let _ = resp.clone().on_hover_text(tooltip);
        return;
    };
    if !resp.hovered() {
        return;
    }

    let parent_transform = ui
        .ctx()
        .layer_transform_to_global(ui.layer_id())
        .unwrap_or(egui::emath::TSTransform::IDENTITY);
    let ui_scale = parent_transform.scaling;
    let global_btn = parent_transform * btn_rect;

    let galley =
        ui.painter()
            .layout_no_wrap(tooltip.to_string(), FontId::proportional(11.5), PRIMARY_BG);
    let pad = Vec2::new(9.0, 5.0);
    let tip_size = (galley.size() + pad * 2.0) * ui_scale;
    let margin = 8.0 * ui_scale;
    let gap = 10.0 * ui_scale;
    let prefer_above = global_btn.bottom() + gap + tip_size.y + 12.0 * ui_scale > mon.bottom();
    let x = (global_btn.center().x - tip_size.x * 0.5).clamp(
        mon.left() + margin,
        (mon.right() - tip_size.x - margin).max(mon.left() + margin),
    );
    let y = if prefer_above {
        (global_btn.top() - gap - tip_size.y).max(mon.top() + margin)
    } else {
        (global_btn.bottom() + gap)
            .min((mon.bottom() - tip_size.y - margin).max(mon.top() + margin))
    };

    let tip_id = egui::Id::unique((
        "reticle-anchored-tooltip",
        global_btn.min.x.to_bits(),
        global_btn.min.y.to_bits(),
    ));
    let scaled = (ui_scale - 1.0).abs() > 1e-4;
    let tip_layer = egui::LayerId::new(egui::Order::Tooltip, tip_id);
    let tip_transform = if scaled {
        egui::emath::TSTransform::new(Vec2::new(x, y), ui_scale)
    } else {
        egui::emath::TSTransform::IDENTITY
    };
    ui.ctx().set_transform_layer(tip_layer, tip_transform);

    egui::Area::new(tip_id)
        .order(egui::Order::Tooltip)
        .interactable(false)
        .constrain(false)
        .fixed_pos(if scaled { Pos2::ZERO } else { Pos2::new(x, y) })
        .show(ui.ctx(), |ui| {
            Frame::new()
                .fill(SURFACE)
                .stroke(Stroke::new(1.0, HAIRLINE))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(9, 5))
                .shadow(Shadow {
                    offset: [0, 6],
                    blur: 16,
                    spread: 0,
                    color: Color32::from_black_alpha(120),
                })
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(tooltip).size(11.5).color(PRIMARY_BG));
                });
        });
}

fn icon_btn(
    ui: &mut egui::Ui,
    paint_icon: Icon,
    tooltip: &str,
    on: bool,
    enabled: bool,
    label: Option<&str>,
    mon_logical: Option<Rect>,
) -> bool {
    icon_btn_rect(ui, paint_icon, tooltip, on, enabled, label, mon_logical).1
}

fn icon_btn_rect(
    ui: &mut egui::Ui,
    paint_icon: Icon,
    tooltip: &str,
    on: bool,
    enabled: bool,
    label: Option<&str>,
    mon_logical: Option<Rect>,
) -> (Rect, bool) {
    let galley = label.map(|txt| {
        ui.painter().layout_no_wrap(
            txt.to_string(),
            FontId::proportional(13.0),
            Color32::PLACEHOLDER,
        )
    });
    let width = if let Some(ref g) = galley {
        9.0 + 16.0 + 6.0 + g.size().x + 11.0
    } else {
        32.0
    };
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), sense);
    let hovered = enabled && resp.hovered();

    let bg = if !enabled {
        Color32::TRANSPARENT
    } else if on {
        ON_BG
    } else if hovered {
        HOVER_BG
    } else {
        Color32::TRANSPARENT
    };
    let fg = if !enabled {
        DISABLED_FG
    } else if on || hovered {
        Color32::WHITE
    } else {
        BTN_FG
    };

    let p = ui.painter();
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(BTN_RADIUS), bg);
    }

    if let Some(g) = galley {
        let icon_c = Pos2::new(rect.left() + 9.0 + 8.0, rect.center().y);
        paint_icon(p, icon_c, fg);
        p.galley(
            Pos2::new(
                rect.left() + 9.0 + 16.0 + 6.0,
                rect.center().y - g.size().y * 0.5,
            ),
            g,
            fg,
        );
    } else {
        paint_icon(p, rect.center(), fg);
    }

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    show_anchored_tooltip(ui, rect, &resp, tooltip, mon_logical);
    (rect, resp.clicked() && enabled)
}

fn plain_btn(ui: &mut egui::Ui, label: &str, tooltip: &str, mon_logical: Option<Rect>) -> bool {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(13.0),
        Color32::PLACEHOLDER,
    );
    let width = 24.0 + galley.size().x;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if hovered {
        p.rect_filled(rect, CornerRadius::same(BTN_RADIUS), HOVER_BG);
    }
    let fg = if hovered { Color32::WHITE } else { BTN_FG };
    p.galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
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

fn primary_copy_btn(
    ui: &mut egui::Ui,
    label: &str,
    tooltip: &str,
    mon_canvas: Option<Rect>,
) -> bool {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), FontId::proportional(13.0), PRIMARY_FG);
    let pad_x = 12.0;
    let icon_w = 16.0;
    let gap = 6.0;
    let kbd_w = 20.0;
    let kbd_ml = 2.0;
    let width = pad_x * 2.0 + icon_w + gap + galley.size().x + gap + kbd_ml + kbd_w;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    let hovered = resp.hovered();
    let down = resp.is_pointer_button_down_on();
    let fill = if down {
        Color32::from_rgb(228, 228, 231)
    } else if hovered {
        Color32::WHITE
    } else {
        PRIMARY_BG
    };

    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(BTN_RADIUS), fill);
    let mut x = rect.left() + pad_x;
    paint_copy_icon(p, Pos2::new(x + icon_w * 0.5, rect.center().y), PRIMARY_FG);
    x += icon_w + gap;
    p.galley(
        Pos2::new(x, rect.center().y - galley.size().y * 0.5),
        galley.clone(),
        PRIMARY_FG,
    );
    x += galley.size().x + gap + kbd_ml;
    let kbd = Rect::from_min_size(Pos2::new(x, rect.center().y - 9.0), Vec2::new(kbd_w, 18.0));
    p.rect_stroke(
        kbd,
        CornerRadius::same(4),
        Stroke::new(1.0, PRIMARY_KBD_BORDER),
        StrokeKind::Inside,
    );
    paint_enter_icon(p, kbd.center(), PRIMARY_KBD_ICON);

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    show_anchored_tooltip(ui, rect, &resp, tooltip, mon_canvas);
    resp.clicked()
}

fn record_primary_btn(
    ui: &mut egui::Ui,
    label: &str,
    tooltip: &str,
    mon_logical: Option<Rect>,
) -> bool {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(13.0),
        Color32::WHITE,
    );
    let pad_x = 12.0;
    let icon_w = 16.0;
    let gap = 6.0;
    let kbd_w = 20.0;
    let kbd_ml = 2.0;
    let width = pad_x * 2.0 + icon_w + gap + galley.size().x + gap + kbd_ml + kbd_w;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    let hovered = resp.hovered();
    let down = resp.is_pointer_button_down_on();
    let fill = if down {
        ACCENT_DOWN
    } else if hovered {
        ACCENT_HOVER
    } else {
        ACCENT
    };

    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(BTN_RADIUS), fill);
    let mut x = rect.left() + pad_x;
    paint_dot_icon(
        p,
        Pos2::new(x + icon_w * 0.5, rect.center().y),
        Color32::WHITE,
    );
    x += icon_w + gap;
    p.galley(
        Pos2::new(x, rect.center().y - galley.size().y * 0.5),
        galley.clone(),
        Color32::WHITE,
    );
    x += galley.size().x + gap + kbd_ml;
    let kbd = Rect::from_min_size(Pos2::new(x, rect.center().y - 9.0), Vec2::new(kbd_w, 18.0));
    p.rect_stroke(
        kbd,
        CornerRadius::same(4),
        Stroke::new(1.0, RECORD_KBD_BORDER),
        StrokeKind::Inside,
    );
    paint_enter_icon(p, kbd.center(), RECORD_KBD_ICON);

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    show_anchored_tooltip(ui, rect, &resp, tooltip, mon_logical);
    resp.clicked()
}

fn swatch_trigger_btn(
    ui: &mut egui::Ui,
    rgba: [u8; 4],
    open: bool,
    mon_canvas: Option<Rect>,
) -> (Rect, bool) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if open {
        p.rect_filled(rect, CornerRadius::same(BTN_RADIUS), ON_BG);
    } else if hovered {
        p.rect_filled(rect, CornerRadius::same(BTN_RADIUS), HOVER_BG);
    }
    let c = rect.center();
    p.circle_filled(c, 7.0, rgba_to_c32(rgba));
    p.circle_stroke(c, 6.5, Stroke::new(1.0, SWATCH_RING));
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    show_anchored_tooltip(ui, rect, &resp, "Ink color", mon_canvas);
    (rect, resp.clicked())
}

fn color_swatch_dot(ui: &mut egui::Ui, rgba: [u8; 4], selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    let p = ui.painter();
    let c = rect.center();
    if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(7), HOVER_BG);
    }
    if selected {
        p.circle_filled(c, 10.5, Color32::WHITE);
        p.circle_filled(c, 9.0, SURFACE);
    }
    p.circle_filled(c, 7.0, rgba_to_c32(rgba));
    if !selected {
        p.circle_stroke(c, 6.5, Stroke::new(1.0, SWATCH_RING));
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn toolbar_divider_v(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(9.0, 18.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.center().x, rect.top()),
            Pos2::new(rect.center().x, rect.bottom()),
        ],
        Stroke::new(1.0, SEP_COLOR),
    );
}

fn toolbar_divider_h(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(32.0, 9.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.center().x - 9.0, rect.center().y),
            Pos2::new(rect.center().x + 9.0, rect.center().y),
        ],
        Stroke::new(1.0, SEP_COLOR),
    );
}
