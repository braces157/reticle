mod bars;
mod keyboard;
mod paint;
mod pointer;

#[cfg(test)]
mod tests;

use super::win32::{OverlayWindow, initial_cursor_state};
pub use super::win32::{hide_overlay_viewport, prepare_overlay_window_cloaked};
use crate::capture::{
    CroppedImage, ScreenRect, VirtualScreenCapture, WindowCandidate, monitor_rects, visible_windows,
};
use crate::snip::annotate::{
    AnnotationDoc, AnnotationOp, AnnotationTool, DraftAnnotation, PALETTE, StrokeSize,
    phys_pt_to_logical, rgba_to_c32,
};
use crate::snip::raster::composite_annotations;
use crate::snip::spotlight::SEL_ACCENT;
use crate::snip::state::{
    CaptureShape, OverlayStage, ScreenPt, SnipCommand, SnipMode, logical_to_phys,
    monitor_under_point, window_under_point,
};
use crate::snip::toolbar::ModeBarEvent;
use bars::FloatingBar;
use egui::{
    Area, Color32, CornerRadius, FontId, Frame, Id, Key, Margin, Order, Pos2, Rect, Sense, Stroke,
    TextEdit, TextureHandle, TextureOptions, Vec2, ViewportBuilder, ViewportId,
};

pub const OVERLAY_VIEWPORT_TITLE: &str = "SnipToolOverlayViewport";

const HANDLE_HIT_RADIUS: f32 = 11.0;

pub fn overlay_viewport_id() -> ViewportId {
    ViewportId::from_hash_of("snip-tool-overlay-viewport")
}

pub enum SnipOverlayResult {
    Completed {
        cropped: CroppedImage,
        command: SnipCommand,
        doc_revision: u64,
    },
    DelayedRecapture {
        delay_secs: u8,
        mode: SnipMode,
    },
    Cancelled,
}

struct PendingText {
    pos: ScreenPt,
    text: String,
    focus_requested: bool,
}

pub struct SnipOverlaySession {
    capture: VirtualScreenCapture,
    monitors: Vec<ScreenRect>,
    windows: Vec<WindowCandidate>,
    texture: TextureHandle,
    stage: OverlayStage,
    capture_shape: CaptureShape,
    mode: SnipMode,
    window: OverlayWindow,
    active_idle_monitor: ScreenRect,
    last_cursor_phys: ScreenPt,
    mode_bar: FloatingBar,
    actions_bar: FloatingBar,
    draw_bar: FloatingBar,
    color_popover: FloatingBar,
    text_area_id: Id,
    text_edit_id: Id,
    text_box_rect: Option<Rect>,

    doc: AnnotationDoc,
    doc_revision: u64,
    active_tool: Option<AnnotationTool>,
    active_color: [u8; 4],
    stroke_size: StrokeSize,
    color_popover_open: bool,
    in_progress: Option<DraftAnnotation>,
    pending_text: Option<PendingText>,
}

impl SnipOverlaySession {
    pub fn new(ctx: &egui::Context, capture: VirtualScreenCapture, mode: SnipMode) -> Self {
        let initial_bounds = capture.bounds();
        let (color_image, (monitors, windows)) = std::thread::scope(|s| {
            let win_handle = std::thread::Builder::new()
                .spawn_scoped(s, || (monitor_rects(), visible_windows(initial_bounds)))
                .ok();
            let img = capture.to_color_image();
            let env = match win_handle {
                Some(handle) => handle
                    .join()
                    .unwrap_or_else(|_| (Vec::new(), Vec::new())),
                None => (monitor_rects(), visible_windows(initial_bounds)),
            };
            (img, env)
        });
        let texture = ctx.load_texture("snip-frozen-desktop", color_image, TextureOptions::NEAREST);
        let (last_cursor_phys, active_idle_monitor) =
            initial_cursor_state(&monitors, initial_bounds);

        Self {
            capture,
            monitors,
            windows,
            texture,
            stage: OverlayStage::Idle,
            capture_shape: CaptureShape::Area,
            mode,
            window: OverlayWindow::new(initial_bounds),
            active_idle_monitor,
            last_cursor_phys,
            mode_bar: FloatingBar::new("snip-capture-mode-bar", 260.0, 48.0),
            actions_bar: FloatingBar::new("snip-actions-bar", 504.0, 48.0),
            draw_bar: FloatingBar::new("snip-draw-tools-bar", 386.0, 48.0),
            color_popover: FloatingBar::new("snip-color-size-popover", 256.0, 40.0),
            text_area_id: Id::unique("snip-inline-text-area"),
            text_edit_id: Id::unique("snip-inline-text-edit"),
            text_box_rect: None,
            doc: AnnotationDoc::default(),
            doc_revision: 0,
            active_tool: None,
            active_color: PALETTE[0],
            stroke_size: StrokeSize::Medium,
            color_popover_open: false,
            in_progress: None,
            pending_text: None,
        }
    }

    pub fn settled_selection(&self) -> Option<(ScreenRect, u64)> {
        if let OverlayStage::Adjusting { rect, drag: None } = self.stage
            && self.in_progress.is_none()
            && self.pending_text.is_none()
        {
            Some((rect, self.doc_revision))
        } else {
            None
        }
    }

    pub fn render_settled_crop(&self) -> Option<(CroppedImage, u64)> {
        let (rect, rev) = self.settled_selection()?;
        let mut cropped = self.capture.crop_to_rgba(rect).ok()?;
        composite_annotations(&mut cropped, &self.doc);
        Some((cropped, rev))
    }

    fn base_viewport_builder() -> ViewportBuilder {
        ViewportBuilder::default()
            .with_title(OVERLAY_VIEWPORT_TITLE)
            // egui-winit's undecorated shadow moves the client area down one pixel.
            // Let Win32 calculate it from our borderless popup style instead.
            .with_decorations(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false)
            .with_has_shadow(false)
            .with_clamp_size_to_monitor_size(false)
    }

    pub fn viewport_builder(&self) -> ViewportBuilder {
        Self::active_viewport_builder()
    }

    fn active_viewport_builder() -> ViewportBuilder {
        // Changing creation attributes recreates the HWND and panics with eframe's hidden root.
        // SetWindowPos handles mixed DPI because winit may use the wrong monitor's scale.
        Self::base_viewport_builder().with_visible(true)
    }

    pub fn hidden_viewport_builder() -> ViewportBuilder {
        Self::base_viewport_builder().with_visible(false)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<SnipOverlayResult> {
        self.window
            .sync(ui.ctx(), ui.max_rect(), self.capture.bounds());
        if let Some(command) = self.handle_keyboard(ui.ctx()) {
            return Some(self.finalize_command(command));
        }
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ui, |ui| self.render_canvas(ui))
            .inner
    }

    fn render_canvas(&mut self, ui: &mut egui::Ui) -> Option<SnipOverlayResult> {
        let canvas = ui.max_rect();
        let response = ui.allocate_rect(canvas, Sense::click_and_drag());
        let ctx = ui.ctx();
        let painter = ui.painter_at(canvas);
        // During mixed-DPI transitions the HWND can cover only part of the captured desktop.
        let bounds = self.window.bounds;
        let uv = compute_overlay_uv(bounds, self.capture.bounds());
        painter.image(self.texture.id(), canvas, uv, Color32::WHITE);

        let (hover, pointer) = ctx.input(|i| (i.pointer.hover_pos(), i.pointer.interact_pos()));
        let over = |rect: Option<Rect>| {
            pointer
                .or(hover)
                .is_some_and(|pos| rect.is_some_and(|r| r.expand(3.0).contains(pos)))
        };
        let over_mode_bar = over(self.mode_bar.rect);
        let over_ui = over_mode_bar
            || over(self.actions_bar.rect)
            || over(self.draw_bar.rect)
            || over(self.color_popover.rect)
            || over(self.text_box_rect);

        if self.stage == OverlayStage::Idle
            && !over_mode_bar
            && let Some(pos) = hover
        {
            let pt = logical_to_phys(pos, canvas, bounds);
            self.last_cursor_phys = pt;
            self.active_idle_monitor = monitor_under_point(pt, &self.monitors, bounds).1;
        }
        let mut command = None;
        if !over_ui {
            command = self.handle_pointer(ctx, &response, canvas, bounds, hover);
        }

        if let Some(rect) = self.stage.selection_rect() {
            self.render_selection_stage(ui, &painter, canvas, rect, hover.filter(|_| !over_ui));
        } else {
            self.text_box_rect = None;
            self.render_idle_preview(&painter, canvas, hover, over_mode_bar);
            let event = self.render_mode_bar(ctx, canvas);
            command = match event {
                Some(ModeBarEvent::SelectShape(shape)) => {
                    self.activate_capture_shape(shape, bounds)
                }
                Some(ModeBarEvent::CaptureAllDisplays) => self.lock_selection(bounds, bounds),
                Some(ModeBarEvent::Cancel) => Some(SnipCommand::Cancel),
                Some(ModeBarEvent::DelayRecapture) => {
                    self.hide_adjusting_toolbars();
                    return Some(SnipOverlayResult::DelayedRecapture {
                        delay_secs: 3,
                        mode: self.mode,
                    });
                }
                None => None,
            }
            .or(command);
        }
        self.render_adjusting_toolbars(ctx, canvas)
            .or(command)
            .map(|cmd| self.finalize_command(cmd))
    }

    fn shape_click_target(&self, pt: ScreenPt, bounds: ScreenRect) -> Option<ScreenRect> {
        match self.capture_shape {
            CaptureShape::Area => None,
            CaptureShape::Window => Some(
                window_under_point(pt, &self.windows)
                    .map(|w| w.rect)
                    .unwrap_or_else(|| monitor_under_point(pt, &self.monitors, bounds).1),
            ),
            CaptureShape::FullScreen => Some(monitor_under_point(pt, &self.monitors, bounds).1),
            CaptureShape::AllDisplays => Some(bounds),
        }
    }

    fn lock_selection(&mut self, rect: ScreenRect, bounds: ScreenRect) -> Option<SnipCommand> {
        let clamped = rect.clamp_to(bounds);
        if !clamped.is_valid_snip() {
            return None;
        }
        self.doc = AnnotationDoc::default();
        self.doc_revision = self.doc_revision.wrapping_add(1);
        self.active_tool = None;
        self.color_popover_open = false;
        self.in_progress = None;
        self.pending_text = None;
        self.text_box_rect = None;
        self.finish_selection(clamped)
    }

    fn finish_selection(&mut self, rect: ScreenRect) -> Option<SnipCommand> {
        self.stage = OverlayStage::Adjusting { rect, drag: None };
        match self.mode {
            SnipMode::QuickCopy => Some(SnipCommand::CopyImage),
            SnipMode::QuickTranslate => Some(SnipCommand::Translate),
            SnipMode::Interactive => None,
        }
    }

    fn activate_capture_shape(
        &mut self,
        shape: CaptureShape,
        bounds: ScreenRect,
    ) -> Option<SnipCommand> {
        self.capture_shape = shape;
        if shape == CaptureShape::FullScreen && self.monitors.len() <= 1 {
            let mon = self.monitors.first().copied().unwrap_or(bounds);
            return self.lock_selection(mon, bounds);
        }
        None
    }

    fn toggle_tool(&mut self, tool: AnnotationTool) {
        self.active_tool = (self.active_tool != Some(tool)).then_some(tool);
    }

    fn commit_pending_text(&mut self) {
        if let Some(pending) = self.pending_text.take() {
            let trimmed = pending.text.trim();
            if !trimmed.is_empty() {
                self.doc.push(AnnotationOp::Text {
                    pos: pending.pos,
                    content: trimmed.to_string(),
                    color: self.active_color,
                    font_px: self.stroke_size.font_px(),
                });
                self.doc_revision = self.doc_revision.wrapping_add(1);
            }
        }
        self.text_box_rect = None;
    }

    fn render_inline_text_editor(&mut self, ctx: &egui::Context, canvas: Rect, bounds: ScreenRect) {
        let Some(ref mut pending) = self.pending_text else {
            self.text_box_rect = None;
            return;
        };

        let scale = if bounds.width > 0 {
            canvas.width() / bounds.width as f32
        } else {
            1.0
        };
        let pos = phys_pt_to_logical(pending.pos, canvas, bounds);
        let font_size = (self.stroke_size.font_px() * scale).max(12.0);
        let color = rgba_to_c32(self.active_color);

        let mut commit = false;
        let mut cancel = false;

        let area_resp = Area::new(self.text_area_id)
            .order(Order::Foreground)
            .fixed_pos(pos - Vec2::new(4.0, 3.0))
            .show(ctx, |ui| {
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(20, 20, 24, 210))
                    .stroke(Stroke::new(1.0, SEL_ACCENT))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(5, 3))
                    .show(ui, |ui| {
                        let edit = TextEdit::singleline(&mut pending.text)
                            .id(self.text_edit_id)
                            .font(FontId::proportional(font_size))
                            .text_color(color)
                            .frame(Frame::NONE)
                            .desired_width(180.0)
                            .hint_text("Type note…");
                        let resp = ui.add(edit);
                        if !pending.focus_requested {
                            resp.request_focus();
                            pending.focus_requested = true;
                        }
                        if ui.input(|i| i.key_pressed(Key::Enter)) {
                            commit = true;
                        } else if ui.input(|i| i.key_pressed(Key::Escape)) {
                            cancel = true;
                        }
                    });
            });

        self.text_box_rect = Some(area_resp.response.rect);

        if cancel {
            self.pending_text = None;
            self.text_box_rect = None;
        } else if commit {
            self.commit_pending_text();
        }
    }

    fn begin_tool_at(&mut self, tool: AnnotationTool, pt: ScreenPt) {
        if tool == AnnotationTool::Text {
            self.pending_text = Some(PendingText {
                pos: pt,
                text: String::new(),
                focus_requested: false,
            });
        } else {
            self.in_progress =
                DraftAnnotation::begin(tool, pt, self.active_color, self.stroke_size);
        }
    }

    fn finalize_command(&mut self, command: SnipCommand) -> SnipOverlayResult {
        if command == SnipCommand::Cancel {
            return SnipOverlayResult::Cancelled;
        }
        self.commit_pending_text();
        let Some(rect) = self.stage.selection_rect() else {
            return SnipOverlayResult::Cancelled;
        };
        match self.capture.crop_to_rgba(rect) {
            Ok(mut cropped) => {
                composite_annotations(&mut cropped, &self.doc);
                SnipOverlayResult::Completed {
                    cropped,
                    command,
                    doc_revision: self.doc_revision,
                }
            }
            Err(err) => {
                log::warn!("Ignoring invalid snip crop: {err}");
                SnipOverlayResult::Cancelled
            }
        }
    }
}

fn compute_overlay_uv(window_rect: ScreenRect, capture_bounds: ScreenRect) -> Rect {
    if capture_bounds.width <= 0 || capture_bounds.height <= 0 {
        return Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    }
    let w = capture_bounds.width as f32;
    let h = capture_bounds.height as f32;
    let u0 = ((window_rect.x - capture_bounds.x) as f32 / w).clamp(0.0, 1.0);
    let v0 = ((window_rect.y - capture_bounds.y) as f32 / h).clamp(0.0, 1.0);
    let u1 = ((window_rect.right() - capture_bounds.x) as f32 / w).clamp(0.0, 1.0);
    let v1 = ((window_rect.bottom() - capture_bounds.y) as f32 / h).clamp(0.0, 1.0);
    Rect::from_min_max(Pos2::new(u0, v0), Pos2::new(u1, v1))
}
