use crate::capture::ScreenRect;
use crate::snip::annotate::{rgba_to_c32, AnnotationTool, StrokeSize, PALETTE};
use crate::snip::state::{CaptureShape, SnipCommand};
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
    SelectShape(CaptureShape),
    CaptureAllDisplays,
    DelayRecapture,
    Cancel,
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

/// Top-center Windows 11 Snipping Tool–style capture mode bar (`48px` tall, icon-only `36×36` buttons).
pub fn render_capture_mode_bar(
    ui: &mut egui::Ui,
    active_shape: CaptureShape,
    monitor_count: usize,
) -> Option<ModeBarEvent> {
    let mut event = None;
    overlay_bar_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);

            if square_icon_btn(
                ui,
                active_shape == CaptureShape::Area,
                true,
                "Area snip (A · Tab)",
                paint_area_icon,
            ) {
                event = Some(ModeBarEvent::SelectShape(CaptureShape::Area));
            }
            if square_icon_btn(
                ui,
                active_shape == CaptureShape::Window,
                true,
                "Window snip (W · Tab)",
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
            if square_icon_btn(
                ui,
                active_shape == CaptureShape::AllDisplays,
                true,
                if monitor_count > 1 {
                    "All displays combined (Tab)"
                } else {
                    "All displays combined"
                },
                paint_all_displays_icon,
            ) {
                event = Some(ModeBarEvent::CaptureAllDisplays);
            }

            toolbar_divider(ui);

            if square_icon_btn(
                ui,
                false,
                true,
                "Capture after 3s delay",
                paint_stopwatch_icon,
            ) {
                event = Some(ModeBarEvent::DelayRecapture);
            }
            if square_icon_btn(ui, false, true, "Cancel (Esc)", paint_close_icon) {
                event = Some(ModeBarEvent::Cancel);
            }
        });
    });
    event
}

/// Top-right selection Actions Bar (`48px` tall): Pin, Save | Text, Translate, Explain, white Copy.
pub fn render_actions_bar(ui: &mut egui::Ui) -> Option<SnipCommand> {
    let mut cmd = None;
    overlay_bar_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);

            if square_icon_btn(ui, false, true, "Pin to screen (P)", paint_pin_icon) {
                cmd = Some(SnipCommand::PinToScreen);
            }
            if square_icon_btn(ui, false, true, "Save PNG (Ctrl+S)", paint_download_icon) {
                cmd = Some(SnipCommand::SavePng);
            }

            toolbar_divider(ui);

            if labeled_action_btn(
                ui,
                "Text",
                false,
                "Extract text on-device (O)",
                paint_text_scan_icon,
            ) {
                cmd = Some(SnipCommand::OcrCopy);
            }
            if labeled_action_btn(
                ui,
                "Translate",
                false,
                "Translate selection (T)",
                paint_translate_icon,
            ) {
                cmd = Some(SnipCommand::Translate);
            }
            if labeled_action_btn(
                ui,
                "Ask",
                false,
                "Quick AI Ask (Q)",
                paint_ask_icon,
            ) {
                cmd = Some(SnipCommand::QuickAsk);
            }
            if labeled_action_btn(
                ui,
                "Explain",
                false,
                "Explain code or content (E)",
                paint_sparkle_icon,
            ) {
                cmd = Some(SnipCommand::ExplainCode);
            }

            ui.add_space(4.0);
            if labeled_action_btn(
                ui,
                "Copy",
                true,
                "Copy image to clipboard (Enter / Ctrl+C)",
                paint_copy_icon,
            ) {
                cmd = Some(SnipCommand::CopyImage);
            }
        });
    });
    cmd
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
    response.on_hover_text(tooltip).clicked() && enabled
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
