mod bars;
mod keyboard;
mod paint;
mod pointer;

#[cfg(test)]
mod tests;

use super::win32::{OverlayWindow, initial_cursor_state};
pub use super::win32::{hide_overlay_viewport, prepare_overlay_window_cloaked};
use crate::capture::{
    CroppedImage, MonitorInfo, ScreenRect, VirtualScreenCapture, WindowCandidate, monitors,
    visible_windows,
};
use crate::record::{MIN_RECORD_SIZE, RecordRequest, RecordSettings, RecordTarget};
use crate::scroll::{MIN_SCROLL_HEIGHT, MIN_SCROLL_WIDTH, ScrollRequest};
use crate::snip::annotate::{
    AnnotationDoc, AnnotationOp, AnnotationTool, DraftAnnotation, PALETTE, StrokeSize,
    phys_pt_to_logical, preview_text_font_size, rgba_to_c32,
};
use crate::snip::raster::composite_annotations;
use crate::snip::spotlight::SEL_ACCENT;
use crate::snip::state::{
    CaptureShape, OverlayIntent, OverlayStage, ScreenPt, SnipCommand, SnipMode, active_monitor_for,
    logical_to_phys, monitor_under_point, window_under_point,
};
use crate::snip::toolbar::{ModeBarEvent, RecordSettingsPopoverEvent};
use bars::FloatingBar;
use egui::{
    Area, Color32, CornerRadius, FontId, Frame, Id, Key, Margin, Order, Pos2, Rect, Sense, Stroke,
    TextEdit, TextureHandle, TextureOptions, Vec2, ViewportBuilder, ViewportId,
};

pub const OVERLAY_VIEWPORT_TITLE: &str = "SnipToolOverlayViewport";

const HANDLE_HIT_RADIUS: f32 = 12.0;

/// Coordinate bridge between the single virtual-desktop overlay canvas (which runs at one Win32
/// HWND DPI, typically the primary monitor's) and the active monitor's own native DIP space.
#[derive(Debug, Clone, Copy)]
pub(super) struct MonitorSpace {
    /// Active monitor rectangle in overlay-canvas logical coordinates.
    pub(super) canvas_rect: Rect,
    /// Active monitor rectangle in its own native DIP coordinates (`min = (0, 0)`).
    pub(super) dp_rect: Rect,
    /// Ratio `active_monitor_dpi / overlay_window_dpi`: converts 1 monitor DIP to overlay canvas units.
    pub(super) ui_scale: f32,
}

impl MonitorSpace {
    pub(super) fn new(
        monitor_phys: ScreenRect,
        monitor_dpi_scale: f32,
        overlay_native_ppp: f32,
        canvas: Rect,
        bounds: ScreenRect,
    ) -> Self {
        let canvas_rect = crate::snip::state::phys_rect_to_logical(monitor_phys, canvas, bounds);
        let ui_scale = (monitor_dpi_scale.max(1.0) / overlay_native_ppp.max(1.0)).clamp(0.25, 4.0);
        let dp_rect = Rect::from_min_size(Pos2::ZERO, canvas_rect.size() / ui_scale);
        Self {
            canvas_rect,
            dp_rect,
            ui_scale,
        }
    }

    pub(super) fn rect_to_dp(self, r: Rect) -> Rect {
        Rect::from_min_max(
            ((r.min - self.canvas_rect.min) / self.ui_scale).to_pos2(),
            ((r.max - self.canvas_rect.min) / self.ui_scale).to_pos2(),
        )
    }

    pub(super) fn pos_to_canvas(self, p: Pos2) -> Pos2 {
        self.canvas_rect.min + p.to_vec2() * self.ui_scale
    }
}

pub fn overlay_viewport_id() -> ViewportId {
    ViewportId::from_hash_of("snip-tool-overlay-viewport")
}

pub enum SnipOverlayResult {
    Completed {
        cropped: CroppedImage,
        command: SnipCommand,
        doc_revision: u64,
    },
    RecordRequested(RecordRequest),
    ScrollRequested(ScrollRequest),
    DelayedRecapture {
        delay_secs: u8,
        mode: SnipMode,
    },
    Cancelled,
}

pub(super) enum KeyOutcome {
    Command(SnipCommand),
    Record(RecordRequest),
}

struct PendingText {
    pos: ScreenPt,
    text: String,
    focus_requested: bool,
}

pub struct SnipOverlaySession {
    capture: VirtualScreenCapture,
    monitor_infos: Vec<MonitorInfo>,
    monitors: Vec<ScreenRect>,
    windows: Vec<WindowCandidate>,
    /// The frozen desktop on the GPU; released in the overlay's last pass.
    texture: Option<TextureHandle>,
    stage: OverlayStage,
    intent: OverlayIntent,
    capture_shape: CaptureShape,
    mode: SnipMode,
    window: OverlayWindow,
    active_idle_monitor: ScreenRect,
    last_cursor_phys: ScreenPt,
    mode_bar: FloatingBar,
    actions_bar: FloatingBar,
    draw_bar: FloatingBar,
    color_popover: FloatingBar,
    record_settings_popover: FloatingBar,
    record_confirm_bar: FloatingBar,
    text_area_id: Id,
    text_edit_id: Id,
    text_box_rect: Option<Rect>,

    record_settings: RecordSettings,
    record_settings_dirty: bool,
    record_settings_open: bool,
    locked_window: Option<WindowCandidate>,
    locked_monitor: Option<MonitorInfo>,
    record_hint: Option<String>,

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
    pub fn new(
        ctx: &egui::Context,
        capture: VirtualScreenCapture,
        mode: SnipMode,
        record_settings: RecordSettings,
    ) -> Self {
        let initial_bounds = capture.bounds();
        let (color_image, (monitor_infos, windows)) = std::thread::scope(|s| {
            let win_handle = std::thread::Builder::new()
                .spawn_scoped(s, || (monitors(), visible_windows(initial_bounds)))
                .ok();
            let img = capture.to_color_image();
            let env = match win_handle {
                Some(handle) => handle.join().unwrap_or_else(|_| (Vec::new(), Vec::new())),
                None => (monitors(), visible_windows(initial_bounds)),
            };
            (img, env)
        });
        let monitors: Vec<ScreenRect> = monitor_infos.iter().map(|m| m.rect).collect();
        let texture = ctx.load_texture("snip-frozen-desktop", color_image, TextureOptions::NEAREST);
        let (last_cursor_phys, active_idle_monitor) =
            initial_cursor_state(&monitors, initial_bounds);
        let intent = if mode == SnipMode::Record {
            OverlayIntent::Record
        } else {
            OverlayIntent::Still
        };

        Self {
            capture,
            monitor_infos,
            monitors,
            windows,
            texture: Some(texture),
            stage: OverlayStage::Idle,
            intent,
            capture_shape: CaptureShape::Area,
            mode,
            window: OverlayWindow::new(initial_bounds),
            active_idle_monitor,
            last_cursor_phys,
            mode_bar: FloatingBar::new("snip-capture-mode-bar", 420.0, 40.0),
            actions_bar: FloatingBar::new("snip-actions-bar", 590.0, 40.0),
            draw_bar: FloatingBar::new("snip-draw-tools-bar", 40.0, 334.0),
            color_popover: FloatingBar::new("snip-color-size-popover", 287.0, 40.0),
            record_settings_popover: FloatingBar::new("snip-record-settings-popover", 264.0, 202.0),
            record_confirm_bar: FloatingBar::new("snip-record-confirm-bar", 236.0, 40.0),
            text_area_id: Id::unique("snip-inline-text-area"),
            text_edit_id: Id::unique("snip-inline-text-edit"),
            text_box_rect: None,
            record_settings,
            record_settings_dirty: false,
            record_settings_open: false,
            locked_window: None,
            locked_monitor: None,
            record_hint: None,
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

    #[cfg(test)]
    pub fn is_record_intent(&self) -> bool {
        self.intent == OverlayIntent::Record
    }

    /// Returns the updated `RecordSettings` (and clears the dirty flag) whenever the user
    /// modified any recording toggle inside the overlay bar or settings popover.
    pub(crate) fn sync_record_settings(&mut self, settings: &RecordSettings) {
        self.record_settings.clone_from(settings);
    }

    pub fn take_updated_record_settings(&mut self) -> Option<RecordSettings> {
        if self.record_settings_dirty {
            self.record_settings_dirty = false;
            Some(self.record_settings.clone())
        } else {
            None
        }
    }

    pub fn settled_selection(&self) -> Option<(ScreenRect, u64)> {
        if self.intent == OverlayIntent::Record {
            return None;
        }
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

    /// Why scrolling capture is unavailable for the current selection, if it is.
    fn scroll_blocker(&self) -> Option<&'static str> {
        let rect = self.stage.selection_rect()?;
        if !self.doc.is_empty() || self.pending_text.is_some() {
            Some("Scrolling capture can’t keep annotations. Undo them first.")
        } else if rect.width < MIN_SCROLL_WIDTH || rect.height < MIN_SCROLL_HEIGHT {
            Some("Select a larger area to use scrolling capture")
        } else {
            None
        }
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
        let outcome = self.frame(ui);
        if outcome.is_some() {
            // Only a pass of this viewport frees it: the root window, which would otherwise,
            // isn't painted while hidden.
            self.texture = None;
        }
        outcome
    }

    fn frame(&mut self, ui: &mut egui::Ui) -> Option<SnipOverlayResult> {
        self.window
            .sync(ui.ctx(), ui.max_rect(), self.capture.bounds());
        if let Some(outcome) = self.handle_keyboard(ui.ctx()) {
            return Some(self.finalize_outcome(outcome));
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
        if let Some(texture) = &self.texture {
            painter.image(texture.id(), canvas, uv, Color32::WHITE);
        }

        let (hover, pointer) = ctx.input(|i| (i.pointer.hover_pos(), i.pointer.interact_pos()));
        let over = |rect: Option<Rect>| {
            pointer
                .or(hover)
                .is_some_and(|pos| rect.is_some_and(|r| r.expand(3.0).contains(pos)))
        };
        let over_mode_bar = over(self.mode_bar.rect) || over(self.record_settings_popover.rect);
        let over_ui = over_mode_bar
            || over(self.actions_bar.rect)
            || over(self.draw_bar.rect)
            || over(self.color_popover.rect)
            || over(self.record_confirm_bar.rect)
            || over(self.text_box_rect);

        if self.stage == OverlayStage::Idle
            && !over_mode_bar
            && let Some(pos) = hover
        {
            let pt = logical_to_phys(pos, canvas, bounds);
            self.last_cursor_phys = pt;
            self.active_idle_monitor = monitor_under_point(pt, &self.monitors, bounds).1;
        }
        if self.record_settings_open && !over_mode_bar && ctx.input(|i| i.pointer.primary_pressed())
        {
            self.record_settings_open = false;
        }

        let mut triggered_cmd: Option<SnipCommand> = None;
        let mut record_request: Option<RecordRequest> = None;
        let mut delay_recapture: Option<u8> = None;
        if !over_ui
            && let Some(outcome) = self.handle_pointer(ctx, &response, canvas, bounds, hover)
        {
            match outcome {
                KeyOutcome::Command(cmd) => triggered_cmd = Some(cmd),
                KeyOutcome::Record(req) => record_request = Some(req),
            }
        }

        if let Some(rect) = self.stage.selection_rect() {
            self.render_selection_stage(ui, &painter, canvas, rect, hover.filter(|_| !over_ui));
        } else {
            self.text_box_rect = None;
            self.render_idle_preview(ctx, &painter, canvas, hover, over_mode_bar);
        }

        let show_mode_bar = match self.stage {
            OverlayStage::Idle => true,
            OverlayStage::Adjusting { drag: None, .. } => self.in_progress.is_none(),
            _ => false,
        };
        if show_mode_bar {
            if let Some(event) = self.render_mode_bar(ctx, canvas, &painter) {
                self.handle_mode_bar_event(event, bounds, &mut triggered_cmd, &mut delay_recapture);
            }
        } else {
            self.mode_bar.rect = None;
            self.record_settings_popover.rect = None;
            self.record_settings_open = false;
        }
        if let Some(outcome) = self.render_adjusting_toolbars(ctx, canvas, &painter) {
            match outcome {
                KeyOutcome::Command(cmd) => triggered_cmd = Some(cmd),
                KeyOutcome::Record(req) => record_request = Some(req),
            }
        }

        if let Some(req) = record_request {
            return Some(SnipOverlayResult::RecordRequested(req));
        }
        if let Some(secs) = delay_recapture {
            let next_mode = if self.intent == OverlayIntent::Record {
                SnipMode::Record
            } else if self.mode == SnipMode::Record {
                SnipMode::Interactive
            } else {
                self.mode
            };
            return Some(SnipOverlayResult::DelayedRecapture {
                delay_secs: secs,
                mode: next_mode,
            });
        }
        triggered_cmd.map(|cmd| self.finalize_command(cmd))
    }

    fn handle_mode_bar_event(
        &mut self,
        event: ModeBarEvent,
        bounds: ScreenRect,
        triggered_cmd: &mut Option<SnipCommand>,
        delay_recapture: &mut Option<u8>,
    ) {
        match event {
            ModeBarEvent::SetIntent(next) => self.set_intent(next, bounds),
            ModeBarEvent::SelectShape(shape) => {
                self.record_hint = None;
                let was_adjusting = self.stage.is_adjusting();
                if was_adjusting && shape != CaptureShape::Area {
                    let single_mon_still_full = self.intent == OverlayIntent::Still
                        && shape == CaptureShape::FullScreen
                        && self.monitors.len() <= 1;
                    if !single_mon_still_full {
                        self.clear_annotation_doc();
                        self.active_tool = None;
                        self.color_popover_open = false;
                        self.in_progress = None;
                        self.pending_text = None;
                        self.text_box_rect = None;
                        self.locked_window = None;
                        self.locked_monitor = None;
                        self.stage = OverlayStage::Idle;
                    }
                }
                if let Some(cmd) = self.activate_capture_shape(shape, bounds) {
                    *triggered_cmd = Some(cmd);
                }
            }
            ModeBarEvent::CaptureAllDisplays => {
                if self.intent == OverlayIntent::Still {
                    self.capture_shape = CaptureShape::AllDisplays;
                    if let Some(cmd) = self.lock_selection(bounds, bounds) {
                        *triggered_cmd = Some(cmd);
                    }
                }
            }
            ModeBarEvent::DelayRecapture => {
                *delay_recapture = Some(3);
            }
            ModeBarEvent::ToggleSystemAudio => {
                self.apply_record_settings_change(|s| s.system_audio = !s.system_audio);
            }
            ModeBarEvent::ToggleMic => {
                self.apply_record_settings_change(|s| s.mic = !s.mic);
            }
            ModeBarEvent::CycleRecordCountdown => {
                self.apply_record_settings_change(RecordSettings::cycle_countdown);
            }
            ModeBarEvent::ToggleRecordSettingsPopover => {
                self.record_settings_open = !self.record_settings_open;
            }
            ModeBarEvent::Cancel => {
                *triggered_cmd = Some(SnipCommand::Cancel);
            }
        }
    }

    fn finalize_outcome(&mut self, outcome: KeyOutcome) -> SnipOverlayResult {
        match outcome {
            KeyOutcome::Command(cmd) => self.finalize_command(cmd),
            KeyOutcome::Record(req) => SnipOverlayResult::RecordRequested(req),
        }
    }

    pub(super) fn set_intent(&mut self, next: OverlayIntent, bounds: ScreenRect) {
        if self.intent == next {
            return;
        }
        self.intent = next;
        self.record_hint = None;

        match next {
            OverlayIntent::Record => {
                self.commit_pending_text();
                self.active_tool = None;
                self.color_popover_open = false;
                self.in_progress = None;
                self.actions_bar.rect = None;
                self.draw_bar.rect = None;
                self.color_popover.rect = None;
                if self.capture_shape == CaptureShape::AllDisplays {
                    self.capture_shape = CaptureShape::FullScreen;
                }
                if let OverlayStage::Adjusting { rect, drag } = self.stage {
                    // Preserve an unchanged locked window (which may legitimately span two
                    // monitors) without clamping its rectangle and breaking Window targeting.
                    let preserves_locked_window =
                        self.locked_window.as_ref().is_some_and(|w| w.rect == rect);
                    if !preserves_locked_window {
                        let mon = active_monitor_for(rect, &self.monitors, bounds);
                        let clamped = rect.clamp_to(mon);
                        if clamped.is_valid_snip() {
                            self.stage = OverlayStage::Adjusting {
                                rect: clamped,
                                drag,
                            };
                        } else {
                            self.stage = OverlayStage::Idle;
                        }
                    }
                }
            }
            OverlayIntent::Still => {
                self.record_settings_open = false;
                self.record_settings_popover.rect = None;
                self.record_confirm_bar.rect = None;
                // Preserve `locked_window`/`locked_monitor` so toggling Still <-> Record without
                // editing geometry does not silently downgrade Window/Display capture to Area.
            }
        }
    }

    pub(super) fn apply_record_settings_change(&mut self, f: impl FnOnce(&mut RecordSettings)) {
        f(&mut self.record_settings);
        self.record_settings.normalize();
        self.record_settings_dirty = true;
    }

    pub(super) fn apply_record_settings_popover_event(&mut self, ev: RecordSettingsPopoverEvent) {
        self.apply_record_settings_change(|s| match ev {
            RecordSettingsPopoverEvent::Quality => s.toggle_quality(),
            RecordSettingsPopoverEvent::Fps => s.toggle_fps(),
            RecordSettingsPopoverEvent::AutoCopy => s.auto_copy = !s.auto_copy,
            RecordSettingsPopoverEvent::Cursor => s.capture_cursor = !s.capture_cursor,
        });
    }

    fn monitor_info_for_point(&self, pt: ScreenPt, fallback: ScreenRect) -> MonitorInfo {
        self.monitor_infos
            .iter()
            .copied()
            .find(|m| m.rect.contains_point(pt.x, pt.y))
            .or_else(|| self.monitor_infos.first().copied())
            .unwrap_or(MonitorInfo {
                rect: fallback,
                hmonitor: 0,
                dpi: 96,
            })
    }

    pub(super) fn monitor_dpi_scale(&self, monitor_phys: ScreenRect, fallback: f32) -> f32 {
        let cx = monitor_phys.x + monitor_phys.width / 2;
        let cy = monitor_phys.y + monitor_phys.height / 2;
        self.monitor_infos
            .iter()
            .find(|m| m.rect == monitor_phys)
            .or_else(|| {
                self.monitor_infos
                    .iter()
                    .find(|m| m.rect.contains_point(cx, cy))
            })
            .map(|m| m.scale_factor())
            .unwrap_or(fallback)
    }

    pub(super) fn monitor_space_for(
        &self,
        ctx: &egui::Context,
        canvas: Rect,
        monitor_phys: ScreenRect,
    ) -> MonitorSpace {
        let overlay_native_ppp = ctx
            .native_pixels_per_point()
            .unwrap_or_else(|| ctx.pixels_per_point())
            .max(1.0);
        let mon_dpi = self.monitor_dpi_scale(monitor_phys, overlay_native_ppp);
        MonitorSpace::new(
            monitor_phys,
            mon_dpi,
            overlay_native_ppp,
            canvas,
            self.window.bounds,
        )
    }

    pub(super) fn ui_scale_for_rect(&self, ctx: &egui::Context, rect: ScreenRect) -> f32 {
        let overlay_native_ppp = ctx
            .native_pixels_per_point()
            .unwrap_or_else(|| ctx.pixels_per_point())
            .max(1.0);
        let mon = active_monitor_for(rect, &self.monitors, self.window.bounds);
        let mon_dpi = self.monitor_dpi_scale(mon, overlay_native_ppp);
        (mon_dpi.max(1.0) / overlay_native_ppp).clamp(0.25, 4.0)
    }

    pub(super) fn build_record_target(
        &self,
        sel_rect: ScreenRect,
        bounds: ScreenRect,
    ) -> Option<RecordTarget> {
        if let Some(ref win) = self.locked_window
            && sel_rect == win.rect
        {
            let monitor_rect = active_monitor_for(win.rect, &self.monitors, bounds);
            return Some(RecordTarget::Window {
                hwnd: win.hwnd,
                title: win.title.clone(),
                initial_rect: win.rect,
                monitor_rect,
            });
        }
        if let Some(mon) = self.locked_monitor
            && sel_rect == mon.rect
        {
            return Some(RecordTarget::Display {
                hmonitor: mon.hmonitor,
                monitor_rect: mon.rect,
            });
        }
        crate::record::target::resolve_area_target(sel_rect, &self.monitor_infos)
    }

    pub(super) fn build_record_request(&mut self, bounds: ScreenRect) -> Option<RecordRequest> {
        let sel_rect = self.stage.selection_rect()?;
        let Some(target) = self.build_record_target(sel_rect, bounds) else {
            let overlaps_any_display = self.monitor_infos.iter().any(|m| {
                let c = sel_rect.clamp_to(m.rect);
                c.width > 0 && c.height > 0
            });
            self.record_hint = Some(if overlaps_any_display {
                format!("Selection too small (minimum {MIN_RECORD_SIZE}×{MIN_RECORD_SIZE})")
            } else {
                "Selection must overlap a display".to_string()
            });
            return None;
        };
        self.record_hint = None;
        Some(RecordRequest {
            target,
            settings: self.record_settings.clone(),
        })
    }

    pub(super) fn try_click_shape_target(
        &mut self,
        pt: ScreenPt,
        bounds: ScreenRect,
    ) -> Option<SnipCommand> {
        if self.intent == OverlayIntent::Record {
            match self.capture_shape {
                CaptureShape::Area => None,
                CaptureShape::Window => {
                    if let Some(win) = window_under_point(pt, &self.windows).cloned() {
                        self.record_hint = None;
                        self.locked_window = Some(win.clone());
                        self.locked_monitor = None;
                        self.lock_record_selection(win.rect, bounds);
                    } else {
                        // Preserve any existing lock & selection if the user clicks empty desktop;
                        // never clear `locked_window` while leaving an adjusting rect behind.
                        self.record_hint = Some("No window under cursor".to_string());
                    }
                    None
                }
                CaptureShape::FullScreen => {
                    let mon = self.monitor_info_for_point(pt, bounds);
                    self.record_hint = None;
                    self.locked_window = None;
                    self.locked_monitor = Some(mon);
                    self.lock_record_selection(mon.rect, bounds);
                    None
                }
                CaptureShape::AllDisplays => {
                    self.capture_shape = CaptureShape::FullScreen;
                    None
                }
            }
        } else {
            self.locked_window = None;
            self.locked_monitor = None;
            let target = self.shape_click_target(pt, bounds)?;
            self.lock_selection(target, bounds)
        }
    }

    fn lock_record_selection(&mut self, rect: ScreenRect, bounds: ScreenRect) {
        let clamped = rect.clamp_to(bounds);
        if !clamped.is_valid_snip() {
            return;
        }
        self.doc = AnnotationDoc::default();
        self.doc_revision = self.doc_revision.wrapping_add(1);
        self.active_tool = None;
        self.color_popover_open = false;
        self.in_progress = None;
        self.pending_text = None;
        self.text_box_rect = None;
        self.record_settings_open = false;
        self.record_settings_popover.rect = None;
        self.stage = OverlayStage::Adjusting {
            rect: clamped,
            drag: None,
        };
    }

    fn shape_click_target(&self, pt: ScreenPt, bounds: ScreenRect) -> Option<ScreenRect> {
        match self.capture_shape {
            CaptureShape::Area => None,
            CaptureShape::Window => {
                if self.intent == OverlayIntent::Record {
                    window_under_point(pt, &self.windows).map(|w| w.rect)
                } else {
                    Some(
                        window_under_point(pt, &self.windows)
                            .map(|w| w.rect)
                            .unwrap_or_else(|| monitor_under_point(pt, &self.monitors, bounds).1),
                    )
                }
            }
            CaptureShape::FullScreen => Some(monitor_under_point(pt, &self.monitors, bounds).1),
            CaptureShape::AllDisplays => {
                if self.intent == OverlayIntent::Record {
                    None
                } else {
                    Some(bounds)
                }
            }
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
        self.locked_window = None;
        self.locked_monitor = None;
        self.finish_selection(clamped)
    }

    fn finish_selection(&mut self, rect: ScreenRect) -> Option<SnipCommand> {
        self.stage = OverlayStage::Adjusting { rect, drag: None };
        match self.mode {
            SnipMode::QuickCopy => Some(SnipCommand::CopyImage),
            SnipMode::QuickTranslate => Some(SnipCommand::Translate),
            SnipMode::Interactive | SnipMode::Record => None,
        }
    }

    fn activate_capture_shape(
        &mut self,
        shape: CaptureShape,
        bounds: ScreenRect,
    ) -> Option<SnipCommand> {
        self.capture_shape = shape;
        if self.intent == OverlayIntent::Still
            && shape == CaptureShape::FullScreen
            && self.monitors.len() <= 1
        {
            let mon = self.monitors.first().copied().unwrap_or(bounds);
            return self.lock_selection(mon, bounds);
        }
        None
    }

    pub(super) fn clear_annotation_doc(&mut self) {
        let had_ops = !self.doc.is_empty();
        if had_ops || self.doc.can_redo() {
            self.doc = AnnotationDoc::default();
            if had_ops {
                self.doc_revision = self.doc_revision.wrapping_add(1);
            }
        }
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
        let Some(pending_pos) = self.pending_text.as_ref().map(|p| p.pos) else {
            self.text_box_rect = None;
            return;
        };

        let scale = if bounds.width > 0 {
            canvas.width() / bounds.width as f32
        } else {
            1.0
        };
        let mon = monitor_under_point(pending_pos, &self.monitors, bounds).1;
        let ui_scale = self.monitor_space_for(ctx, canvas, mon).ui_scale;
        let pos = phys_pt_to_logical(pending_pos, canvas, bounds);
        let font_size = preview_text_font_size(self.stroke_size.font_px(), scale);
        let color = rgba_to_c32(self.active_color);
        let Some(ref mut pending) = self.pending_text else {
            return;
        };

        let mut commit = false;
        let mut cancel = false;

        let area_resp = Area::new(self.text_area_id)
            .order(Order::Foreground)
            .constrain(false)
            .fixed_pos(pos - Vec2::new(4.0, 3.0) * ui_scale)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(26, 26, 29, 224))
                    .stroke(Stroke::new((1.0 * ui_scale).max(0.75), SEL_ACCENT))
                    .corner_radius(CornerRadius::same((4.0 * ui_scale).round().max(1.0) as u8))
                    .inner_margin(Margin::symmetric(
                        (5.0 * ui_scale).round().max(1.0) as i8,
                        (3.0 * ui_scale).round().max(1.0) as i8,
                    ))
                    .show(ui, |ui| {
                        let edit = TextEdit::singleline(&mut pending.text)
                            .id(self.text_edit_id)
                            .font(FontId::proportional(font_size))
                            .text_color(color)
                            .frame(Frame::NONE)
                            .desired_width(180.0 * ui_scale)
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
        // Scrolling capture grabs the live screen, not this frozen one.
        if command == SnipCommand::ScrollCapture {
            let bounds = self.capture.bounds();
            return SnipOverlayResult::ScrollRequested(ScrollRequest {
                region: rect.clamp_to(bounds),
                monitor: active_monitor_for(rect, &self.monitors, bounds),
            });
        }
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
