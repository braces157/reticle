pub(crate) use super::icons::*;
pub use super::spotlight::{
    dim_color, paint_dimmed_surround, paint_selection_size_tag, paint_window_spotlight_frame,
    paint_window_spotlight_tag, SEL_ACCENT,
};
use crate::snip::annotate::{rgba_to_c32, AnnotationTool, StrokeSize, PALETTE};
use crate::snip::state::{CaptureShape, SnipCommand};
use crate::ui::theme;
use egui::{
    Color32, CornerRadius, CursorIcon, FontId, Frame, Margin, Pos2, Rect, Sense, Shadow, Stroke,
    Vec2,
};

type Icon = fn(&egui::Painter, Pos2, Color32);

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

fn bar_row(ui: &mut egui::Ui, spacing: f32, content: impl FnOnce(&mut egui::Ui)) {
    overlay_bar_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(spacing, 0.0);
            content(ui);
        });
    });
}

pub fn render_capture_mode_bar(
    ui: &mut egui::Ui,
    active_shape: CaptureShape,
    monitor_count: usize,
) -> Option<ModeBarEvent> {
    let mut event = None;
    bar_row(ui, 4.0, |ui| {
        let fullscreen = if monitor_count > 1 {
            "Full Screen — click a display (F · Tab)"
        } else {
            "Full Screen (F · Tab)"
        };
        let all_displays = if monitor_count > 1 {
            "All displays combined (Tab)"
        } else {
            "All displays combined"
        };
        for (shape, tip, icon) in [
            (
                CaptureShape::Area,
                "Area snip (A · Tab)",
                paint_area_icon as Icon,
            ),
            (
                CaptureShape::Window,
                "Window snip (W · Tab)",
                paint_window_icon,
            ),
            (CaptureShape::FullScreen, fullscreen, paint_monitor_icon),
            (
                CaptureShape::AllDisplays,
                all_displays,
                paint_all_displays_icon,
            ),
        ] {
            if square_icon_btn(ui, active_shape == shape, true, tip, icon) {
                event = Some(if shape == CaptureShape::AllDisplays {
                    ModeBarEvent::CaptureAllDisplays
                } else {
                    ModeBarEvent::SelectShape(shape)
                });
            }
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
    event
}

pub fn render_actions_bar(ui: &mut egui::Ui) -> Option<SnipCommand> {
    let mut cmd = None;
    bar_row(ui, 4.0, |ui| {
        if square_icon_btn(ui, false, true, "Pin to screen (P)", paint_pin_icon) {
            cmd = Some(SnipCommand::PinToScreen);
        }
        if square_icon_btn(ui, false, true, "Save PNG (Ctrl+S)", paint_download_icon) {
            cmd = Some(SnipCommand::SavePng);
        }

        toolbar_divider(ui);

        for (label, tip, icon, action) in [
            (
                "Text",
                "Extract text on-device (O)",
                paint_text_scan_icon as Icon,
                SnipCommand::OcrCopy,
            ),
            (
                "Translate",
                "Translate selection (T)",
                paint_translate_icon,
                SnipCommand::Translate,
            ),
            (
                "Ask",
                "Quick AI Ask (Q)",
                paint_ask_icon,
                SnipCommand::QuickAsk,
            ),
            (
                "Explain",
                "Explain code or content (E)",
                paint_sparkle_icon,
                SnipCommand::ExplainCode,
            ),
        ] {
            if labeled_action_btn(ui, label, false, tip, icon) {
                cmd = Some(action);
            }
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
    cmd
}

pub fn render_draw_tools_bar(
    ui: &mut egui::Ui,
    state: &DrawBarViewState,
) -> (Option<DrawBarEvent>, Option<Rect>) {
    let mut event = None;
    let mut swatch_rect = None;

    bar_row(ui, 4.0, |ui| {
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

        if square_icon_btn(ui, false, state.can_undo, "Undo (Ctrl+Z)", paint_undo_icon) {
            event = Some(DrawBarEvent::Undo);
        }
        if square_icon_btn(ui, false, state.can_redo, "Redo (Ctrl+Y)", paint_redo_icon) {
            event = Some(DrawBarEvent::Redo);
        }
    });

    (event, swatch_rect)
}

pub fn render_color_size_popover(
    ui: &mut egui::Ui,
    active_color: [u8; 4],
    stroke_size: StrokeSize,
) -> Option<DrawBarEvent> {
    let mut event = None;
    bar_row(ui, 6.0, |ui| {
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
    paint_icon: Icon,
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
        Color32::from_rgb(212, 212, 216)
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
    paint_icon: Icon,
) -> bool {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(13.0),
        Color32::PLACEHOLDER,
    );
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
        (
            fill,
            if hovered {
                Color32::WHITE
            } else {
                theme::TEXT_SECONDARY
            },
        )
    };

    let p = ui.painter();
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), bg);
    }
    paint_icon(
        p,
        Pos2::new(rect.left() + pad_x + icon_w * 0.5, rect.center().y),
        fg,
    );
    p.galley(
        Pos2::new(
            rect.left() + pad_x + icon_w + gap,
            rect.center().y - galley.size().y * 0.5,
        ),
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
