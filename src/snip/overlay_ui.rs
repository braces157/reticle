use crate::capture::{
    monitors, visible_windows, CroppedImage, MonitorInfo, ScreenRect, VirtualScreenCapture,
    WindowCandidate,
};
use crate::record::{RecordRequest, RecordSettings, RecordTarget, MIN_RECORD_SIZE};
use crate::snip::annotate::{
    paint_op, phys_pt_to_logical, rgba_to_c32, AnnotationDoc, AnnotationOp, AnnotationTool,
    DraftAnnotation, StrokeSize, PALETTE,
};
use crate::snip::raster::composite_annotations;
use crate::snip::state::{
    active_monitor_for, apply_drag, compute_actions_bar_pos, compute_draw_bar_pos,
    compute_mode_bar_pos, hit_test_handle, logical_to_phys, monitor_under_point,
    phys_rect_to_logical, window_under_point, CaptureShape, DragMode, OverlayIntent, OverlayStage,
    ResizeHandle, ScreenPt, SnipCommand, SnipMode,
};
use crate::snip::toolbar::{
    dim_color, paint_dimmed_surround, paint_selection_size_tag, paint_window_spotlight_frame,
    paint_window_spotlight_tag, render_actions_bar, render_capture_mode_bar,
    render_color_size_popover, render_draw_tools_bar, render_record_confirm_bar,
    render_record_settings_popover, ActionsBarEvent, DrawBarEvent, DrawBarViewState, ModeBarEvent,
    RecordBarEvent, RecordSettingsPopoverEvent, SEL_ACCENT,
};
use egui::{
    Area, Color32, CornerRadius, CursorIcon, FocusDirection, FontId, Frame, Id, Key, Margin,
    Modifiers, Order, Pos2, Rect, Sense, Stroke, StrokeKind, TextEdit, TextureHandle,
    TextureOptions, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
};
use windows::core::w;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_COLOR_NONE,
    DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetCursorPos, GetWindowLongPtrW, GetWindowRect, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, GWL_STYLE, HWND_TOPMOST, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOSENDCHANGING, WS_BORDER, WS_CAPTION, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
    WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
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
    RecordRequested(RecordRequest),
    DelayedRecapture {
        delay_secs: u8,
        mode: SnipMode,
    },
    Cancelled,
}

enum KeyOutcome {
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
    texture: TextureHandle,
    stage: OverlayStage,
    intent: OverlayIntent,
    capture_shape: CaptureShape,
    mode: SnipMode,
    revealed: bool,
    cloak_frames: u8,
    stable_frames: u8,
    reposition_attempts: u8,
    window_phys_rect: ScreenRect,
    active_idle_monitor: ScreenRect,
    last_cursor_phys: ScreenPt,
    mode_bar_id: Id,
    actions_bar_id: Id,
    draw_bar_id: Id,
    color_popover_id: Id,
    record_settings_popover_id: Id,
    record_confirm_bar_id: Id,
    text_area_id: Id,
    text_edit_id: Id,
    last_mode_bar_size: Vec2,
    last_actions_bar_size: Vec2,
    last_draw_bar_size: Vec2,
    last_color_popover_size: Vec2,
    last_record_settings_popover_size: Vec2,
    last_record_confirm_bar_size: Vec2,
    mode_bar_rect: Option<Rect>,
    actions_bar_rect: Option<Rect>,
    draw_bar_rect: Option<Rect>,
    color_popover_rect: Option<Rect>,
    record_settings_popover_rect: Option<Rect>,
    record_confirm_bar_rect: Option<Rect>,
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
        // Run BGRA->ColorImage conversion in parallel with Win32 monitor/window enumeration so
        // DWM window queries add zero wall-clock latency to snip overlay open.
        let (color_image, (monitor_infos, windows)) = std::thread::scope(|s| {
            let win_handle = s.spawn(|| (monitors(), visible_windows(initial_bounds)));
            let img = capture.to_color_image();
            let env = win_handle.join().unwrap_or_else(|_| (Vec::new(), Vec::new()));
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
            texture,
            stage: OverlayStage::Idle,
            intent,
            capture_shape: CaptureShape::Area,
            mode,
            revealed: false,
            cloak_frames: 0,
            stable_frames: 0,
            reposition_attempts: 0,
            window_phys_rect: initial_bounds,
            active_idle_monitor,
            last_cursor_phys,
            mode_bar_id: Id::unique("snip-capture-mode-bar"),
            actions_bar_id: Id::unique("snip-actions-bar"),
            draw_bar_id: Id::unique("snip-draw-tools-bar"),
            color_popover_id: Id::unique("snip-color-size-popover"),
            record_settings_popover_id: Id::unique("snip-record-settings-popover"),
            record_confirm_bar_id: Id::unique("snip-record-confirm-bar"),
            text_area_id: Id::unique("snip-inline-text-area"),
            text_edit_id: Id::unique("snip-inline-text-edit"),
            last_mode_bar_size: Vec2::new(340.0, 48.0),
            last_actions_bar_size: Vec2::new(540.0, 48.0),
            last_draw_bar_size: Vec2::new(386.0, 48.0),
            last_color_popover_size: Vec2::new(256.0, 40.0),
            last_record_settings_popover_size: Vec2::new(240.0, 128.0),
            last_record_confirm_bar_size: Vec2::new(420.0, 48.0),
            mode_bar_rect: None,
            actions_bar_rect: None,
            draw_bar_rect: None,
            color_popover_rect: None,
            record_settings_popover_rect: None,
            record_confirm_bar_rect: None,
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
    pub fn take_updated_record_settings(&mut self) -> Option<RecordSettings> {
        if self.record_settings_dirty {
            self.record_settings_dirty = false;
            Some(self.record_settings.clone())
        } else {
            None
        }
    }

    /// Returns `(rect, doc_revision)` when the selection box is stationary (mouse released,
    /// not dragging handles, not actively drawing or typing text) — safe to speculatively prefetch.
    /// Always returns `None` in Record intent so image/OCR prefetch never fires for video capture.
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

    /// Crops the currently settled selection with any committed annotations composited.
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
        // Keep all window-creation attributes identical to `hidden_viewport_builder()` so
        // `ViewportBuilder::patch` never requests window recreation (which panics in eframe 0.37
        // when root is hidden). Deliberately omit `with_position` / `with_inner_size` because
        // winit converts logical coords using the wrong monitor's DPI on mixed-DPI multi-monitor
        // setups; exact physical placement is handled exclusively via Win32 `SetWindowPos`.
        Self::base_viewport_builder().with_visible(true)
    }

    pub fn hidden_viewport_builder() -> ViewportBuilder {
        // Deliberately omit `with_inner_size` so hiding the overlay after a snip preserves its
        // exact multi-monitor HWND geometry and DPI for instant, zero-jump subsequent Alt+O triggers.
        Self::base_viewport_builder().with_visible(false)
    }

    fn sync_window_phys_rect(&mut self, expected: ScreenRect) -> Option<windows::Win32::Foundation::HWND> {
        // SAFETY: Reads the physical bounding rect of our own uniquely titled overlay HWND.
        unsafe {
            let hwnd = FindWindowW(None, w!("SnipToolOverlayViewport")).ok()?;
            if hwnd.is_invalid() {
                return None;
            }
            let mut wr = RECT::default();
            if GetWindowRect(hwnd, &mut wr).is_ok() {
                let w = wr.right - wr.left;
                let h = wr.bottom - wr.top;
                if w > 0 && h > 0 {
                    self.window_phys_rect = ScreenRect {
                        x: wr.left,
                        y: wr.top,
                        width: w,
                        height: h,
                    };
                    return Some(hwnd);
                }
            }
            self.window_phys_rect = expected;
            Some(hwnd)
        }
    }

    fn ensure_win32_bounds_and_reveal(&mut self, ctx: &egui::Context, canvas_logical: Rect) {
        let b = self.capture.bounds();
        let hwnd = self.sync_window_phys_rect(b);

        if !self.revealed {
            // Stay invisibly cloaked (`DWMWA_CLOAK = 1`) until Win32 bounds, `WM_DPICHANGED`,
            // AND the OpenGL/egui swapchain have all stabilized at exact `(b.x, b.y, b.w, b.h)`
            // and swapped a full pixel-aligned frame to DWM. This eliminates both white flash
            // and any visible multi-monitor move/snap-back jump on Alt+O.
            set_overlay_cloaked(true);
            self.cloak_frames = self.cloak_frames.saturating_add(1);

            let bounds_match = self.window_phys_rect == b;
            let ppp = ctx.pixels_per_point().max(1.0);
            let gl_matches = is_gl_canvas_synced(canvas_logical, ppp, b);

            // winit restores WS_CAPTION when showing the window, even at the correct size.
            let style_changed = hwnd.is_some_and(apply_overlay_tool_popup_style);
            if (style_changed || !bounds_match) && let Some(hwnd) = hwnd {
                // SAFETY: Sizes our own cloaked overlay viewport in exact physical pixels.
                // `SWP_NOSENDCHANGING` bypasses `WM_GETMINMAXINFO` single-monitor clamping.
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        b.x,
                        b.y,
                        b.width,
                        b.height,
                        SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
                    );
                }
                let _ = self.sync_window_phys_rect(b);
                self.stable_frames = 0;
            } else if bounds_match && gl_matches {
                self.stable_frames = self.stable_frames.saturating_add(1);
            } else {
                self.stable_frames = 0;
            }

            // Reveal once we have 2 consecutive settled frames (at least 1 full-size GL swap
            // already in DWM) or after a short safety cap (~160ms) so we never stay hidden.
            let ready_to_reveal = self.stable_frames >= 2 || self.cloak_frames >= 10;
            if ready_to_reveal {
                if let Some(hwnd) = hwnd {
                    // SAFETY: Atomically reveals our already-positioned, already-painted overlay.
                    unsafe {
                        set_overlay_cloaked(false);
                        let _ = SetForegroundWindow(hwnd);
                    }
                } else {
                    set_overlay_cloaked(false);
                }
                self.revealed = true;
            } else {
                ctx.request_repaint();
            }
            return;
        }

        // Post-reveal drift guard (should rarely trigger now that stabilization happens cloaked).
        if self.window_phys_rect != b
            && self.reposition_attempts < 4
            && let Some(hwnd) = hwnd
        {
            self.reposition_attempts += 1;
            // SAFETY: Restores exact physical multi-monitor bounds on our own overlay HWND.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    b.x,
                    b.y,
                    b.width,
                    b.height,
                    SWP_NOACTIVATE | SWP_NOSENDCHANGING,
                );
            }
            let _ = self.sync_window_phys_rect(b);
            ctx.request_repaint();
        }
    }

    /// Renders the interactive overlay inside its viewport and returns `Some(result)` when finished.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<SnipOverlayResult> {
        let ctx = ui.ctx().clone();
        self.ensure_win32_bounds_and_reveal(&ctx, ui.max_rect());

        if let Some(outcome) = self.handle_keyboard(&ctx) {
            return Some(match outcome {
                KeyOutcome::Command(cmd) => self.finalize_command(cmd),
                KeyOutcome::Record(req) => SnipOverlayResult::RecordRequested(req),
            });
        }

        let mut triggered_cmd: Option<SnipCommand> = None;
        let mut record_request: Option<RecordRequest> = None;
        let mut delay_recapture: Option<u8> = None;
        let capture_bounds = self.capture.bounds();
        // Always map canvas pixels and texture UVs against the HWND's ACTUAL physical rect so
        // Monitor 2 can never bleed onto Monitor 1 even during mixed-DPI transitions.
        let bounds = self.window_phys_rect;
        let uv_rect = compute_overlay_uv(bounds, capture_bounds);

        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ui, |ui| {
                let canvas = ui.max_rect();
                let response = ui.allocate_rect(canvas, Sense::click_and_drag());
                let painter = ui.painter_at(canvas);

                painter.image(self.texture.id(), canvas, uv_rect, Color32::WHITE);

                let hover_pos = ctx.input(|i| i.pointer.hover_pos());
                let pointer_pos = ctx.input(|i| i.pointer.interact_pos()).or(hover_pos);
                let over_mode_bar = pointer_pos.is_some_and(|p| {
                    self.mode_bar_rect.is_some_and(|r| r.expand(3.0).contains(p))
                        || self
                            .record_settings_popover_rect
                            .is_some_and(|r| r.expand(3.0).contains(p))
                });
                let over_ui = over_mode_bar
                    || pointer_pos.is_some_and(|p| {
                        self.actions_bar_rect.is_some_and(|r| r.expand(3.0).contains(p))
                            || self.draw_bar_rect.is_some_and(|r| r.expand(3.0).contains(p))
                            || self.color_popover_rect.is_some_and(|r| r.expand(3.0).contains(p))
                            || self
                                .record_confirm_bar_rect
                                .is_some_and(|r| r.expand(3.0).contains(p))
                            || self.text_box_rect.is_some_and(|r| r.expand(3.0).contains(p))
                    });

                if matches!(self.stage, OverlayStage::Idle)
                    && !over_mode_bar
                    && let Some(pos) = hover_pos
                {
                    let pt = logical_to_phys(pos, canvas, bounds);
                    self.last_cursor_phys = pt;
                    self.active_idle_monitor = monitor_under_point(pt, &self.monitors, bounds).1;
                }

                if self.record_settings_open
                    && !over_mode_bar
                    && ctx.input(|i| i.pointer.primary_pressed())
                {
                    self.record_settings_open = false;
                }

                if !over_ui
                    && let Some(outcome) =
                        self.handle_pointer(&ctx, &response, canvas, bounds, hover_pos)
                {
                    match outcome {
                        KeyOutcome::Command(cmd) => triggered_cmd = Some(cmd),
                        KeyOutcome::Record(req) => record_request = Some(req),
                    }
                }

                if let Some(sel_phys) = self.stage.selection_rect() {
                    self.mode_bar_rect = None;
                    self.record_settings_popover_rect = None;
                    self.record_settings_open = false;
                    let sel_logical = phys_rect_to_logical(sel_phys, canvas, bounds);

                    // Paint committed + in-progress annotations clipped to the selection crop (Still only)
                    if self.intent == OverlayIntent::Still {
                        let clip_painter = ui.painter_at(sel_logical);
                        for op in &self.doc.ops {
                            paint_op(&clip_painter, op, &self.capture, canvas, bounds);
                        }
                        if let Some(ref draft) = self.in_progress {
                            paint_op(&clip_painter, &draft.op, &self.capture, canvas, bounds);
                        }
                    }

                    paint_dimmed_surround(&painter, canvas, sel_logical);

                    let active_mon = active_monitor_for(sel_phys, &self.monitors, bounds);
                    let mon_logical = phys_rect_to_logical(active_mon, canvas, bounds);
                    let fits_single_mon = sel_phys.x >= active_mon.x
                        && sel_phys.y >= active_mon.y
                        && sel_phys.right() <= active_mon.right()
                        && sel_phys.bottom() <= active_mon.bottom();
                    let border_clip = if fits_single_mon { mon_logical } else { canvas };

                    let touches_edge = sel_phys.x <= bounds.x
                        || sel_phys.y <= bounds.y
                        || sel_phys.right() >= bounds.right()
                        || sel_phys.bottom() >= bounds.bottom()
                        || (fits_single_mon
                            && (sel_phys.x <= active_mon.x
                                || sel_phys.y <= active_mon.y
                                || sel_phys.right() >= active_mon.right()
                                || sel_phys.bottom() >= active_mon.bottom()));
                    painter.with_clip_rect(border_clip).rect_stroke(
                        sel_logical,
                        0.0,
                        Stroke::new(if touches_edge { 2.0 } else { 1.5 }, SEL_ACCENT),
                        if touches_edge {
                            StrokeKind::Inside
                        } else {
                            StrokeKind::Middle
                        },
                    );

                    if self.stage.is_adjusting() {
                        let active_handle = match self.stage {
                            OverlayStage::Adjusting {
                                drag: Some(DragMode::Resize { handle, .. }),
                                ..
                            } => Some(handle),
                            _ => hover_pos
                                .filter(|_| !over_ui && self.in_progress.is_none())
                                .and_then(|p| hit_test_handle(p, sel_logical, HANDLE_HIT_RADIUS)),
                        };
                        paint_resize_handles(&painter, sel_logical, border_clip, active_handle);
                    }

                    if self.intent == OverlayIntent::Still {
                        paint_selection_size_tag(
                            &painter,
                            sel_logical,
                            sel_phys,
                            canvas,
                            self.actions_bar_rect,
                        );
                        self.render_inline_text_editor(&ctx, canvas, bounds);
                    } else {
                        self.text_box_rect = None;
                    }
                } else {
                    self.text_box_rect = None;
                    match self.capture_shape {
                        CaptureShape::Area => {
                            painter.rect_filled(canvas, 0.0, dim_color());
                            if !over_mode_bar && let Some(pos) = hover_pos {
                                let guide = Stroke::new(
                                    1.0,
                                    Color32::from_rgba_unmultiplied(226, 232, 240, 110),
                                );
                                painter.line_segment(
                                    [
                                        Pos2::new(canvas.left(), pos.y),
                                        Pos2::new(canvas.right(), pos.y),
                                    ],
                                    guide,
                                );
                                painter.line_segment(
                                    [
                                        Pos2::new(pos.x, canvas.top()),
                                        Pos2::new(pos.x, canvas.bottom()),
                                    ],
                                    guide,
                                );
                            }
                        }
                        CaptureShape::Window => {
                            let preview = if !over_mode_bar {
                                let pt = hover_pos
                                    .map(|pos| logical_to_phys(pos, canvas, bounds))
                                    .unwrap_or(self.last_cursor_phys);
                                if let Some(win) = window_under_point(pt, &self.windows) {
                                    self.record_hint = None;
                                    Some((win.rect, win.title.clone()))
                                } else if self.intent == OverlayIntent::Record {
                                    None
                                } else {
                                    let (idx, mon) =
                                        monitor_under_point(pt, &self.monitors, bounds);
                                    let label = if self.monitors.len() > 1 {
                                        format!("Display {idx}")
                                    } else {
                                        "Desktop".to_string()
                                    };
                                    Some((mon, label))
                                }
                            } else {
                                None
                            };

                            if let Some((target_phys, label)) = preview {
                                let target_log =
                                    phys_rect_to_logical(target_phys, canvas, bounds);
                                paint_dimmed_surround(&painter, canvas, target_log);
                                paint_window_spotlight_frame(&painter, target_log, canvas);
                                paint_window_spotlight_tag(
                                    &painter,
                                    target_log,
                                    target_phys,
                                    canvas,
                                    &label,
                                );
                            } else {
                                painter.rect_filled(canvas, 0.0, dim_color());
                            }
                        }
                        CaptureShape::FullScreen => {
                            let (idx, target_mon) = if !over_mode_bar
                                && let Some(pos) = hover_pos
                            {
                                let pt = logical_to_phys(pos, canvas, bounds);
                                monitor_under_point(pt, &self.monitors, bounds)
                            } else {
                                let center = ScreenPt {
                                    x: self.active_idle_monitor.x
                                        + self.active_idle_monitor.width / 2,
                                    y: self.active_idle_monitor.y
                                        + self.active_idle_monitor.height / 2,
                                };
                                monitor_under_point(center, &self.monitors, bounds)
                            };
                            let mon_log = phys_rect_to_logical(target_mon, canvas, bounds);
                            paint_dimmed_surround(&painter, canvas, mon_log);
                            paint_window_spotlight_frame(
                                &painter.with_clip_rect(mon_log),
                                mon_log,
                                mon_log,
                            );
                            let label = if self.monitors.len() > 1 {
                                format!("Display {idx}")
                            } else {
                                "Full Screen".to_string()
                            };
                            paint_window_spotlight_tag(
                                &painter,
                                mon_log,
                                target_mon,
                                canvas,
                                &label,
                            );
                        }
                        CaptureShape::AllDisplays => {
                            if self.monitors.is_empty() {
                                paint_window_spotlight_frame(&painter, canvas, canvas);
                            } else {
                                for &mon in &self.monitors {
                                    let mon_log = phys_rect_to_logical(mon, canvas, bounds);
                                    paint_window_spotlight_frame(&painter, mon_log, canvas);
                                }
                            }
                            let tag_mon_log =
                                phys_rect_to_logical(self.active_idle_monitor, canvas, bounds);
                            paint_window_spotlight_tag(
                                &painter,
                                tag_mon_log,
                                bounds,
                                canvas,
                                "All Displays",
                            );
                        }
                    }

                    // Top-center unified Screenshot / Record mode bar
                    let mon_log = phys_rect_to_logical(self.active_idle_monitor, canvas, bounds);
                    let bar_pos = compute_mode_bar_pos(mon_log, self.last_mode_bar_size);
                    let area_resp = Area::new(self.mode_bar_id)
                        .order(Order::Foreground)
                        .fixed_pos(bar_pos)
                        .show(&ctx, |ui| {
                            render_capture_mode_bar(
                                ui,
                                self.intent,
                                self.capture_shape,
                                self.monitors.len().max(1),
                                &self.record_settings,
                                self.record_settings_open,
                            )
                        });
                    let bar_rect = area_resp.response.rect;
                    self.mode_bar_rect = Some(bar_rect);
                    if (bar_rect.size() - self.last_mode_bar_size).length_sq() > 1.0 {
                        self.last_mode_bar_size = bar_rect.size();
                        ctx.request_repaint();
                    }
                    let (mode_ev, gear_rect) = area_resp.inner;
                    if let Some(ev) = mode_ev {
                        match ev {
                            ModeBarEvent::SetIntent(next) => {
                                self.set_intent(next, bounds);
                            }
                            ModeBarEvent::SelectShape(shape) => {
                                self.record_hint = None;
                                if let Some(cmd) = self.activate_capture_shape(shape, bounds) {
                                    triggered_cmd = Some(cmd);
                                }
                            }
                            ModeBarEvent::CaptureAllDisplays => {
                                if self.intent == OverlayIntent::Still
                                    && let Some(cmd) = self.lock_selection(bounds, bounds)
                                {
                                    triggered_cmd = Some(cmd);
                                }
                            }
                            ModeBarEvent::DelayRecapture => {
                                delay_recapture = Some(3);
                            }
                            ModeBarEvent::ToggleSystemAudio => {
                                self.apply_record_settings_change(|s| {
                                    s.system_audio = !s.system_audio;
                                });
                            }
                            ModeBarEvent::ToggleMic => {
                                self.apply_record_settings_change(|s| {
                                    s.mic = !s.mic;
                                });
                            }
                            ModeBarEvent::CycleRecordCountdown => {
                                self.apply_record_settings_change(RecordSettings::cycle_countdown);
                            }
                            ModeBarEvent::ToggleRecordSettingsPopover => {
                                self.record_settings_open = !self.record_settings_open;
                            }
                            ModeBarEvent::Cancel => {
                                triggered_cmd = Some(SnipCommand::Cancel);
                            }
                        }
                    }

                    // Optional [⚙] recording settings popover anchored below the gear button
                    if self.intent == OverlayIntent::Record && self.record_settings_open {
                        let anchor_x = gear_rect
                            .map(|r| r.center().x)
                            .unwrap_or_else(|| bar_rect.right() - 60.0);
                        let pop_w = self.last_record_settings_popover_size.x;
                        let pop_h = self.last_record_settings_popover_size.y;
                        let pop_x = (anchor_x - pop_w * 0.5).clamp(
                            mon_log.left() + 8.0,
                            (mon_log.right() - pop_w - 8.0).max(mon_log.left() + 8.0),
                        );
                        let pop_y = (bar_rect.bottom() + 8.0)
                            .min((mon_log.bottom() - pop_h - 8.0).max(mon_log.top() + 8.0));
                        let pop_resp = Area::new(self.record_settings_popover_id)
                            .order(Order::Tooltip)
                            .fixed_pos(Pos2::new(pop_x, pop_y))
                            .show(&ctx, |ui| {
                                render_record_settings_popover(ui, &self.record_settings)
                            });
                        self.record_settings_popover_rect = Some(pop_resp.response.rect);
                        if (pop_resp.response.rect.size() - self.last_record_settings_popover_size)
                            .length_sq()
                            > 1.0
                        {
                            self.last_record_settings_popover_size = pop_resp.response.rect.size();
                            ctx.request_repaint();
                        }
                        if let Some(ev) = pop_resp.inner {
                            self.apply_record_settings_popover_event(ev);
                        }
                    } else {
                        self.record_settings_popover_rect = None;
                    }

                    if let Some(ref hint) = self.record_hint {
                        paint_record_hint_pill(
                            &painter,
                            Pos2::new(bar_rect.center().x, bar_rect.bottom() + 14.0),
                            hint,
                        );
                    }
                }

                // Floating toolbars when Adjusting & not actively dragging or drawing
                if let OverlayStage::Adjusting {
                    rect: sel_phys,
                    drag: None,
                } = self.stage
                    && self.in_progress.is_none()
                {
                    let sel_logical = phys_rect_to_logical(sel_phys, canvas, bounds);
                    let active_mon = active_monitor_for(sel_phys, &self.monitors, bounds);
                    let mon_logical = phys_rect_to_logical(active_mon, canvas, bounds);

                    if self.intent == OverlayIntent::Record {
                        self.actions_bar_rect = None;
                        self.draw_bar_rect = None;
                        self.color_popover_rect = None;

                        let bar_pos = compute_draw_bar_pos(
                            sel_logical,
                            self.last_record_confirm_bar_size,
                            mon_logical,
                            false,
                        );
                        let confirm_resp = Area::new(self.record_confirm_bar_id)
                            .order(Order::Foreground)
                            .fixed_pos(bar_pos)
                            .show(&ctx, |ui| {
                                render_record_confirm_bar(
                                    ui,
                                    sel_phys,
                                    &self.record_settings,
                                    mon_logical,
                                )
                            });
                        let confirm_rect = confirm_resp.response.rect;
                        self.record_confirm_bar_rect = Some(confirm_rect);
                        if (confirm_rect.size() - self.last_record_confirm_bar_size).length_sq()
                            > 1.0
                        {
                            self.last_record_confirm_bar_size = confirm_rect.size();
                            ctx.request_repaint();
                        }
                        if let Some(ev) = confirm_resp.inner {
                            match ev {
                                RecordBarEvent::StartRecord => {
                                    if let Some(req) = self.build_record_request(bounds) {
                                        record_request = Some(req);
                                    }
                                }
                                RecordBarEvent::ToggleSystemAudio => {
                                    self.apply_record_settings_change(|s| {
                                        s.system_audio = !s.system_audio;
                                    });
                                }
                                RecordBarEvent::ToggleMic => {
                                    self.apply_record_settings_change(|s| {
                                        s.mic = !s.mic;
                                    });
                                }
                                RecordBarEvent::CycleCountdown => {
                                    self.apply_record_settings_change(
                                        RecordSettings::cycle_countdown,
                                    );
                                }
                                RecordBarEvent::SwitchToStill => {
                                    self.set_intent(OverlayIntent::Still, bounds);
                                }
                                RecordBarEvent::Cancel => {
                                    triggered_cmd = Some(SnipCommand::Cancel);
                                }
                            }
                        }

                        if let Some(ref hint) = self.record_hint {
                            paint_record_hint_pill(
                                &painter,
                                Pos2::new(confirm_rect.center().x, confirm_rect.top() - 18.0),
                                hint,
                            );
                        }
                    } else {
                        self.record_confirm_bar_rect = None;

                        // 1) Top-right Actions Bar (8px above selection, right-aligned)
                        let act_pos = compute_actions_bar_pos(
                            sel_logical,
                            self.last_actions_bar_size,
                            mon_logical,
                        );
                        let act_resp = Area::new(self.actions_bar_id)
                            .order(Order::Foreground)
                            .fixed_pos(act_pos)
                            .show(&ctx, render_actions_bar);
                        let act_rect = act_resp.response.rect;
                        self.actions_bar_rect = Some(act_rect);
                        if (act_rect.size() - self.last_actions_bar_size).length_sq() > 1.0 {
                            self.last_actions_bar_size = act_rect.size();
                            ctx.request_repaint();
                        }
                        if let Some(ev) = act_resp.inner {
                            match ev {
                                ActionsBarEvent::Command(cmd) => {
                                    triggered_cmd = Some(cmd);
                                }
                                ActionsBarEvent::SwitchToRecord => {
                                    self.set_intent(OverlayIntent::Record, bounds);
                                }
                            }
                        }

                        // 2) Bottom-center Drawing Tools Bar (12px below selection, centered)
                        let actions_below = act_rect.top() >= sel_logical.bottom();
                        let draw_pos = compute_draw_bar_pos(
                            sel_logical,
                            self.last_draw_bar_size,
                            mon_logical,
                            actions_below,
                        );
                        let draw_state = DrawBarViewState {
                            active_tool: self.active_tool,
                            active_color: self.active_color,
                            can_undo: self.doc.can_undo(),
                            can_redo: self.doc.can_redo(),
                            color_popover_open: self.color_popover_open,
                        };
                        let draw_resp = Area::new(self.draw_bar_id)
                            .order(Order::Foreground)
                            .fixed_pos(draw_pos)
                            .show(&ctx, |ui| render_draw_tools_bar(ui, &draw_state));
                        let draw_rect = draw_resp.response.rect;
                        self.draw_bar_rect = Some(draw_rect);
                        if (draw_rect.size() - self.last_draw_bar_size).length_sq() > 1.0 {
                            self.last_draw_bar_size = draw_rect.size();
                            ctx.request_repaint();
                        }
                        let (draw_ev, swatch_rect) = draw_resp.inner;
                        if let Some(ev) = draw_ev {
                            self.apply_draw_bar_event(ev);
                        }

                        // 3) Optional compact color & stroke-size popover anchored to the color dot
                        if self.color_popover_open {
                            let anchor_x = swatch_rect
                                .map(|r| r.center().x)
                                .unwrap_or_else(|| draw_rect.center().x);
                            let pop_w = self.last_color_popover_size.x;
                            let pop_h = self.last_color_popover_size.y;
                            let pop_x = (anchor_x - pop_w * 0.5).clamp(
                                mon_logical.left() + 8.0,
                                (mon_logical.right() - pop_w - 8.0).max(mon_logical.left() + 8.0),
                            );
                            let pop_y =
                                if draw_rect.bottom() + 8.0 + pop_h <= mon_logical.bottom() - 8.0 {
                                    draw_rect.bottom() + 8.0
                                } else {
                                    (draw_rect.top() - 8.0 - pop_h).max(mon_logical.top() + 8.0)
                                };
                            let pop_resp = Area::new(self.color_popover_id)
                                .order(Order::Tooltip)
                                .fixed_pos(Pos2::new(pop_x, pop_y))
                                .show(&ctx, |ui| {
                                    render_color_size_popover(
                                        ui,
                                        self.active_color,
                                        self.stroke_size,
                                    )
                                });
                            self.color_popover_rect = Some(pop_resp.response.rect);
                            if (pop_resp.response.rect.size() - self.last_color_popover_size)
                                .length_sq()
                                > 1.0
                            {
                                self.last_color_popover_size = pop_resp.response.rect.size();
                                ctx.request_repaint();
                            }
                            if let Some(ev) = pop_resp.inner {
                                self.apply_draw_bar_event(ev);
                            }
                        } else {
                            self.color_popover_rect = None;
                        }
                    }
                } else {
                    self.actions_bar_rect = None;
                    self.draw_bar_rect = None;
                    self.color_popover_rect = None;
                    self.record_confirm_bar_rect = None;
                }
            });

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

    fn set_intent(&mut self, next: OverlayIntent, bounds: ScreenRect) {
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
                self.actions_bar_rect = None;
                self.draw_bar_rect = None;
                self.color_popover_rect = None;
                if self.capture_shape == CaptureShape::AllDisplays {
                    self.capture_shape = CaptureShape::FullScreen;
                }
                if let OverlayStage::Adjusting { rect, drag } = self.stage {
                    // Preserve an unchanged locked window (which may legitimately span two
                    // monitors) without clamping its rectangle and breaking Window targeting.
                    let preserves_locked_window = self
                        .locked_window
                        .as_ref()
                        .is_some_and(|w| w.rect == rect);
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
                self.record_settings_popover_rect = None;
                self.record_confirm_bar_rect = None;
                // Preserve `locked_window`/`locked_monitor` so toggling Still <-> Record without
                // editing geometry does not silently downgrade Window/Display capture to Area.
            }
        }
    }

    fn apply_record_settings_change(&mut self, f: impl FnOnce(&mut RecordSettings)) {
        f(&mut self.record_settings);
        self.record_settings.normalize();
        self.record_settings_dirty = true;
    }

    fn apply_record_settings_popover_event(&mut self, ev: RecordSettingsPopoverEvent) {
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
            })
    }

    fn build_record_target(&self, sel_rect: ScreenRect, bounds: ScreenRect) -> Option<RecordTarget> {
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
        if let Some(target) = crate::record::target::resolve_area_target(sel_rect, &self.monitor_infos)
        {
            return Some(target);
        }
        let crop_phys = crate::record::target::clamp_area_to_monitor(sel_rect, bounds)?;
        Some(RecordTarget::Area {
            hmonitor: 0,
            monitor_rect: bounds,
            crop_phys,
        })
    }

    fn build_record_request(&mut self, bounds: ScreenRect) -> Option<RecordRequest> {
        let sel_rect = self.stage.selection_rect()?;
        let Some(target) = self.build_record_target(sel_rect, bounds) else {
            self.record_hint = Some(format!(
                "Selection too small (minimum {MIN_RECORD_SIZE}×{MIN_RECORD_SIZE})"
            ));
            return None;
        };
        self.record_hint = None;
        Some(RecordRequest {
            target,
            settings: self.record_settings.clone(),
        })
    }

    fn try_click_shape_target(&mut self, pt: ScreenPt, bounds: ScreenRect) -> Option<SnipCommand> {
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
        self.record_settings_popover_rect = None;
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
        self.stage = OverlayStage::Adjusting {
            rect: clamped,
            drag: None,
        };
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

    fn apply_draw_bar_event(&mut self, event: DrawBarEvent) {
        match event {
            DrawBarEvent::ToggleTool(tool) => {
                self.commit_pending_text();
                self.color_popover_open = false;
                self.active_tool = if self.active_tool == Some(tool) {
                    None
                } else {
                    Some(tool)
                };
            }
            DrawBarEvent::ToggleColorPopover => {
                self.color_popover_open = !self.color_popover_open;
            }
            DrawBarEvent::SelectColor(col) => {
                self.active_color = col;
                self.color_popover_open = false;
            }
            DrawBarEvent::SelectSize(size) => {
                self.stroke_size = size;
            }
            DrawBarEvent::Undo => {
                self.commit_pending_text();
                self.doc.undo();
                self.doc_revision = self.doc_revision.wrapping_add(1);
            }
            DrawBarEvent::Redo => {
                self.doc.redo();
                self.doc_revision = self.doc_revision.wrapping_add(1);
            }
        }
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

    fn handle_keyboard(&mut self, ctx: &egui::Context) -> Option<KeyOutcome> {
        // When typing inside inline TextEdit, let it handle Enter/Esc/letters
        if self.pending_text.is_some() {
            return None;
        }

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            return Some(KeyOutcome::Command(SnipCommand::Cancel));
        }

        if matches!(self.stage, OverlayStage::Idle) {
            let (tab_next, tab_prev, a, w, f, r, enter) = ctx.input_mut(|i| {
                let plain = !i.modifiers.ctrl && !i.modifiers.alt && !i.modifiers.command;
                let tab_prev =
                    plain && i.modifiers.shift && i.consume_key(Modifiers::SHIFT, Key::Tab);
                let tab_next =
                    plain && !i.modifiers.shift && i.consume_key(Modifiers::NONE, Key::Tab);
                (
                    tab_next,
                    tab_prev,
                    plain && i.key_pressed(Key::A),
                    plain && i.key_pressed(Key::W),
                    plain && i.key_pressed(Key::F),
                    plain && i.key_pressed(Key::R),
                    plain && i.consume_key(Modifiers::NONE, Key::Enter),
                )
            });
            let bounds = self.window_phys_rect;
            if tab_next || tab_prev {
                self.capture_shape = self.capture_shape.cycle_for_intent(
                    self.intent,
                    self.monitors.len() > 1,
                    tab_prev,
                );
                self.record_hint = None;
                // Cancel egui's built-in Tab focus traversal so mode-bar buttons never steal
                // focus or intercept a subsequent Enter key press.
                ctx.memory_mut(|m| {
                    m.move_focus(FocusDirection::None);
                    if let Some(id) = m.focused() {
                        m.surrender_focus(id);
                    }
                });
                return None;
            } else if a {
                self.capture_shape = CaptureShape::Area;
                self.record_hint = None;
            } else if w {
                self.capture_shape = CaptureShape::Window;
                self.record_hint = None;
            } else if f {
                self.record_hint = None;
                return self
                    .activate_capture_shape(CaptureShape::FullScreen, bounds)
                    .map(KeyOutcome::Command);
            } else if r && self.intent == OverlayIntent::Still {
                self.set_intent(OverlayIntent::Record, bounds);
            } else if enter {
                return self
                    .try_click_shape_target(self.last_cursor_phys, bounds)
                    .map(KeyOutcome::Command);
            }
            return None;
        }

        let OverlayStage::Adjusting { mut rect, drag } = self.stage else {
            return None;
        };
        if drag.is_some() || self.in_progress.is_some() {
            return None;
        }

        if self.intent == OverlayIntent::Record {
            let (shift, enter, r, nudge) = ctx.input(|i| {
                let ctrl = i.modifiers.matches_logically(Modifiers::CTRL);
                let shift = i.modifiers.shift;
                let plain = !ctrl && !i.modifiers.alt;
                let step = if shift { 10 } else { 1 };
                let dx = if i.key_pressed(Key::ArrowRight) {
                    step
                } else if i.key_pressed(Key::ArrowLeft) {
                    -step
                } else {
                    0
                };
                let dy = if i.key_pressed(Key::ArrowDown) {
                    step
                } else if i.key_pressed(Key::ArrowUp) {
                    -step
                } else {
                    0
                };
                (
                    shift,
                    i.key_pressed(Key::Enter),
                    plain && i.key_pressed(Key::R),
                    (dx, dy),
                )
            });
            let _ = shift;
            let bounds = self.window_phys_rect;
            if enter || r {
                return self.build_record_request(bounds).map(KeyOutcome::Record);
            }
            if nudge != (0, 0) {
                let mon = active_monitor_for(rect, &self.monitors, bounds);
                let max_x = (mon.right() - rect.width).max(mon.x);
                let max_y = (mon.bottom() - rect.height).max(mon.y);
                rect.x = (rect.x + nudge.0).clamp(mon.x, max_x);
                rect.y = (rect.y + nudge.1).clamp(mon.y, max_y);
                self.locked_window = None;
                self.locked_monitor = None;
                self.stage = OverlayStage::Adjusting { rect, drag: None };
            }
            return None;
        }

        let (ctrl, shift, enter, c, s, z, y, o, t, e, q, p, r, num, nudge) = ctx.input(|i| {
            let ctrl = i.modifiers.matches_logically(Modifiers::CTRL);
            let shift = i.modifiers.shift;
            let plain = !ctrl && !i.modifiers.alt;
            let step = if shift { 10 } else { 1 };
            let dx = if i.key_pressed(Key::ArrowRight) {
                step
            } else if i.key_pressed(Key::ArrowLeft) {
                -step
            } else {
                0
            };
            let dy = if i.key_pressed(Key::ArrowDown) {
                step
            } else if i.key_pressed(Key::ArrowUp) {
                -step
            } else {
                0
            };
            let num = if plain && i.key_pressed(Key::Num1) {
                Some(AnnotationTool::Rect)
            } else if plain && i.key_pressed(Key::Num2) {
                Some(AnnotationTool::Arrow)
            } else if plain && i.key_pressed(Key::Num3) {
                Some(AnnotationTool::Pen)
            } else if plain && i.key_pressed(Key::Num4) {
                Some(AnnotationTool::Highlight)
            } else if plain && i.key_pressed(Key::Num5) {
                Some(AnnotationTool::Mosaic)
            } else if plain && i.key_pressed(Key::Num6) {
                Some(AnnotationTool::Text)
            } else {
                None
            };
            (
                ctrl,
                shift,
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::C),
                i.key_pressed(Key::S),
                i.key_pressed(Key::Z),
                i.key_pressed(Key::Y),
                plain && i.key_pressed(Key::O),
                plain && i.key_pressed(Key::T),
                plain && i.key_pressed(Key::E),
                plain && i.key_pressed(Key::Q),
                plain && i.key_pressed(Key::P),
                plain && i.key_pressed(Key::R),
                num,
                (dx, dy),
            )
        });

        if ctrl && z && !shift {
            self.doc.undo();
            self.doc_revision = self.doc_revision.wrapping_add(1);
            return None;
        }
        if ctrl && (y || (z && shift)) {
            self.doc.redo();
            self.doc_revision = self.doc_revision.wrapping_add(1);
            return None;
        }
        if let Some(tool) = num {
            self.active_tool = if self.active_tool == Some(tool) {
                None
            } else {
                Some(tool)
            };
            return None;
        }

        if r {
            self.set_intent(OverlayIntent::Record, self.window_phys_rect);
            return None;
        }
        if enter || (ctrl && c) {
            return Some(KeyOutcome::Command(SnipCommand::CopyImage));
        }
        if ctrl && s {
            return Some(KeyOutcome::Command(SnipCommand::SavePng));
        }
        if p {
            return Some(KeyOutcome::Command(SnipCommand::PinToScreen));
        }
        if o {
            return Some(KeyOutcome::Command(SnipCommand::OcrCopy));
        }
        if t {
            return Some(KeyOutcome::Command(SnipCommand::Translate));
        }
        if q {
            return Some(KeyOutcome::Command(SnipCommand::QuickAsk));
        }
        if e {
            return Some(KeyOutcome::Command(SnipCommand::ExplainCode));
        }

        if nudge != (0, 0) {
            let bounds = self.capture.bounds();
            let max_x = (bounds.right() - rect.width).max(bounds.x);
            let max_y = (bounds.bottom() - rect.height).max(bounds.y);
            rect.x = (rect.x + nudge.0).clamp(bounds.x, max_x);
            rect.y = (rect.y + nudge.1).clamp(bounds.y, max_y);
            self.stage = OverlayStage::Adjusting { rect, drag: None };
        }

        None
    }

    fn handle_pointer(
        &mut self,
        ctx: &egui::Context,
        response: &egui::Response,
        canvas: Rect,
        bounds: ScreenRect,
        hover_pos: Option<Pos2>,
    ) -> Option<KeyOutcome> {
        let primary_down = ctx.input(|i| i.pointer.primary_down());
        let primary_pressed = ctx.input(|i| i.pointer.primary_pressed());
        let primary_released = ctx.input(|i| i.pointer.primary_released());
        let secondary_clicked = ctx.input(|i| i.pointer.secondary_clicked());
        let interact_pos = ctx.input(|i| i.pointer.interact_pos()).or(hover_pos);

        let cursor_icon = match self.stage {
            OverlayStage::Idle => match self.capture_shape {
                CaptureShape::Area => CursorIcon::Crosshair,
                CaptureShape::Window | CaptureShape::FullScreen | CaptureShape::AllDisplays => {
                    CursorIcon::PointingHand
                }
            },
            OverlayStage::Selecting { .. } => CursorIcon::Crosshair,
            OverlayStage::Adjusting { rect, drag } => {
                if self.in_progress.is_some() {
                    CursorIcon::Crosshair
                } else if let Some(d) = drag {
                    match d {
                        DragMode::Move { .. } => CursorIcon::Grabbing,
                        DragMode::Resize { handle, .. } => handle_cursor(handle),
                    }
                } else if let Some(p) = hover_pos {
                    let sel_log = phys_rect_to_logical(rect, canvas, bounds);
                    if let Some(h) = hit_test_handle(p, sel_log, HANDLE_HIT_RADIUS) {
                        handle_cursor(h)
                    } else if sel_log.contains(p) {
                        if self.active_tool == Some(AnnotationTool::Text) {
                            CursorIcon::Text
                        } else if self.active_tool.is_some() {
                            CursorIcon::Crosshair
                        } else {
                            CursorIcon::Grab
                        }
                    } else {
                        CursorIcon::Crosshair
                    }
                } else {
                    CursorIcon::Crosshair
                }
            }
        };
        ctx.set_cursor_icon(cursor_icon);

        if secondary_clicked {
            if self.pending_text.is_some() {
                self.pending_text = None;
                self.text_box_rect = None;
                return None;
            }
            if self.in_progress.is_some() {
                self.in_progress = None;
                return None;
            }
            if self.active_tool.is_some() {
                self.active_tool = None;
                return None;
            }
            return match self.stage {
                OverlayStage::Idle => Some(KeyOutcome::Command(SnipCommand::Cancel)),
                OverlayStage::Selecting { .. } | OverlayStage::Adjusting { .. } => {
                    self.doc = AnnotationDoc::default();
                    self.locked_window = None;
                    self.locked_monitor = None;
                    self.record_hint = None;
                    self.stage = OverlayStage::Idle;
                    if self.intent == OverlayIntent::Still
                        && self.capture_shape == CaptureShape::FullScreen
                        && self.monitors.len() <= 1
                    {
                        self.capture_shape = CaptureShape::Area;
                    }
                    None
                }
            };
        }

        // Handle active in-progress annotation stroke
        if let Some(mut draft) = self.in_progress.take() {
            if let Some(pos) = interact_pos {
                let pt = logical_to_phys(pos, canvas, bounds);
                draft.update(pt);
            }
            if primary_released || !primary_down {
                if draft.is_meaningful() {
                    self.doc.push(draft.op);
                    self.doc_revision = self.doc_revision.wrapping_add(1);
                }
            } else {
                self.in_progress = Some(draft);
            }
            return None;
        }

        let (press, release) = ctx.input(|i| {
            let mut buttons = i.events.iter().filter_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    ..
                } => Some((*pressed, *pos)),
                _ => None,
            });
            let press = match self.stage {
                OverlayStage::Idle => buttons.find_map(|(down, pos)| down.then_some(pos)),
                _ => None,
            };
            let release = buttons.find_map(|(down, pos)| (!down).then_some(pos));
            (press, release)
        });
        if let Some(press) = press {
            let anchor = logical_to_phys(press, canvas, bounds);
            if self.capture_shape != CaptureShape::Area {
                return self
                    .try_click_shape_target(anchor, bounds)
                    .map(KeyOutcome::Command);
            }
            self.locked_window = None;
            self.locked_monitor = None;
            self.record_hint = None;
            self.stage = OverlayStage::Selecting {
                anchor,
                current: anchor,
            };
        }

        match self.stage {
            OverlayStage::Idle => {}
            OverlayStage::Selecting {
                anchor,
                mut current,
            } => {
                if let Some(pos) = release.or(interact_pos) {
                    current = logical_to_phys(pos, canvas, bounds);
                }
                let clamp_bounds = if self.intent == OverlayIntent::Record {
                    monitor_under_point(anchor, &self.monitors, bounds).1
                } else {
                    bounds
                };
                if release.is_some() || !primary_down {
                    let rect = ScreenRect::from_points(anchor.x, anchor.y, current.x, current.y)
                        .clamp_to(clamp_bounds);
                    if rect.is_valid_snip() {
                        self.stage = OverlayStage::Adjusting { rect, drag: None };
                        if self.intent == OverlayIntent::Still {
                            match self.mode {
                                SnipMode::QuickCopy => {
                                    return Some(KeyOutcome::Command(SnipCommand::CopyImage));
                                }
                                SnipMode::QuickTranslate => {
                                    return Some(KeyOutcome::Command(SnipCommand::Translate));
                                }
                                SnipMode::Interactive | SnipMode::Record => {}
                            }
                        }
                    } else {
                        self.stage = OverlayStage::Idle;
                    }
                } else {
                    self.stage = OverlayStage::Selecting { anchor, current };
                }
            }
            OverlayStage::Adjusting { rect, drag } => {
                let sel_log = phys_rect_to_logical(rect, canvas, bounds);
                if drag.is_none()
                    && self.active_tool.is_none()
                    && response.double_clicked()
                    && interact_pos.is_some_and(|p| sel_log.contains(p))
                {
                    if self.intent == OverlayIntent::Record {
                        return self.build_record_request(bounds).map(KeyOutcome::Record);
                    }
                    return Some(KeyOutcome::Command(SnipCommand::CopyImage));
                }

                if let Some(active_drag) = drag {
                    if let Some(pos) = interact_pos {
                        let cursor = logical_to_phys(pos, canvas, bounds);
                        let clamp_bounds = if self.intent == OverlayIntent::Record {
                            let orig = match active_drag {
                                DragMode::Move { original, .. }
                                | DragMode::Resize { original, .. } => original,
                            };
                            active_monitor_for(orig, &self.monitors, bounds)
                        } else {
                            bounds
                        };
                        let next_rect = apply_drag(active_drag, cursor, clamp_bounds);
                        if next_rect != rect {
                            self.locked_window = None;
                            self.locked_monitor = None;
                            self.record_hint = None;
                        }
                        self.stage = OverlayStage::Adjusting {
                            rect: next_rect,
                            drag: if primary_released || !primary_down {
                                None
                            } else {
                                Some(active_drag)
                            },
                        };
                    } else if primary_released || !primary_down {
                        self.stage = OverlayStage::Adjusting { rect, drag: None };
                    }
                } else if primary_pressed && let Some(pos) = interact_pos {
                    self.color_popover_open = false;
                    self.commit_pending_text();
                    let pt: ScreenPt = logical_to_phys(pos, canvas, bounds);
                    if let Some(handle) = hit_test_handle(pos, sel_log, HANDLE_HIT_RADIUS) {
                        let anchor = handle.phys_anchor(rect);
                        self.stage = OverlayStage::Adjusting {
                            rect,
                            drag: Some(DragMode::Resize {
                                handle,
                                original: rect,
                                offset_x: anchor.x - pt.x,
                                offset_y: anchor.y - pt.y,
                            }),
                        };
                    } else if sel_log.contains(pos) {
                        if self.intent == OverlayIntent::Still
                            && let Some(tool) = self.active_tool
                        {
                            self.begin_tool_at(tool, pt);
                        } else {
                            self.stage = OverlayStage::Adjusting {
                                rect,
                                drag: Some(DragMode::Move {
                                    grab_x: pt.x - rect.x,
                                    grab_y: pt.y - rect.y,
                                    original: rect,
                                }),
                            };
                        }
                    } else if self.active_tool.is_none() {
                        if self.capture_shape != CaptureShape::Area {
                            return self
                                .try_click_shape_target(pt, bounds)
                                .map(KeyOutcome::Command);
                        }
                        self.doc = AnnotationDoc::default();
                        self.locked_window = None;
                        self.locked_monitor = None;
                        self.record_hint = None;
                        self.stage = OverlayStage::Selecting {
                            anchor: pt,
                            current: pt,
                        };
                    }
                }
            }
        }

        None
    }

    fn begin_tool_at(&mut self, tool: AnnotationTool, pt: ScreenPt) {
        if tool == AnnotationTool::Text {
            self.pending_text = Some(PendingText {
                pos: pt,
                text: String::new(),
                focus_requested: false,
            });
        } else {
            self.in_progress = DraftAnnotation::begin(tool, pt, self.active_color, self.stroke_size);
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

fn paint_record_hint_pill(painter: &egui::Painter, center_pos: Pos2, text: &str) {
    let galley = painter.layout_no_wrap(
        text.to_string(),
        FontId::proportional(11.5),
        crate::ui::theme::TEXT_SECONDARY,
    );
    let pad = Vec2::new(10.0, 5.0);
    let pill = Rect::from_center_size(center_pos, galley.size() + pad * 2.0);
    painter.rect_filled(
        pill,
        CornerRadius::same(crate::ui::theme::RADIUS_MD),
        crate::ui::theme::BG_OVERLAY_BAR,
    );
    painter.rect_stroke(
        pill,
        CornerRadius::same(crate::ui::theme::RADIUS_MD),
        Stroke::new(1.0, crate::ui::theme::BORDER_SUBTLE),
        StrokeKind::Inside,
    );
    painter.galley(pill.min + pad, galley, crate::ui::theme::TEXT_SECONDARY);
}

fn set_overlay_cloaked(cloaked: bool) {
    let flag: i32 = i32::from(cloaked);
    // SAFETY: Standard DWM cloak attribute on our own uniquely titled overlay window.
    unsafe {
        if let Ok(hwnd) = FindWindowW(None, w!("SnipToolOverlayViewport"))
            && !hwnd.is_invalid()
        {
            let disable_transitions: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const disable_transitions).cast(),
                std::mem::size_of_val(&disable_transitions) as u32,
            );
            let no_border: u32 = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&raw const no_border).cast(),
                std::mem::size_of_val(&no_border) as u32,
            );
            let square_corners = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const square_corners).cast(),
                std::mem::size_of_val(&square_corners) as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CLOAK,
                (&raw const flag).cast(),
                std::mem::size_of_val(&flag) as u32,
            );
        }
    }
}

/// Checks whether the egui/OpenGL canvas physical dimensions match the target virtual screen
/// within a tiny DPI rounding tolerance (4 physical px).
fn is_gl_canvas_synced(canvas_logical: Rect, ppp: f32, expected: ScreenRect) -> bool {
    let phys_w = (canvas_logical.width() * ppp).round() as i32;
    let phys_h = (canvas_logical.height() * ppp).round() as i32;
    (phys_w - expected.width).abs() <= 4 && (phys_h - expected.height).abs() <= 4
}

/// Computes the normalized texture UV rectangle for the sub-region of `capture_bounds`
/// physically covered by `window_rect`, guaranteeing 1:1 pixel alignment on mixed-DPI monitors.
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

/// Computes Win32 `GWL_STYLE` and `GWL_EXSTYLE` for a true borderless topmost tool overlay
/// (`WS_POPUP` + `WS_EX_TOOLWINDOW`, no `WS_CAPTION`/`WS_THICKFRAME`/`WS_EX_APPWINDOW`).
/// This prevents Windows tiling window managers (GlazeWM, komorebi, FancyZones) and Aero Snap
/// from hijacking, tiling, or shifting the multi-monitor overlay onto Monitor 1 on Alt+O.
fn compute_overlay_window_styles(cur_style: u32, cur_ex_style: u32) -> (u32, u32) {
    let strip_style = WS_CAPTION.0
        | WS_THICKFRAME.0
        | WS_MINIMIZEBOX.0
        | WS_MAXIMIZEBOX.0
        | WS_SYSMENU.0
        | WS_BORDER.0
        | WS_DLGFRAME.0;
    let new_style = (cur_style & !strip_style) | WS_POPUP.0 | WS_CLIPSIBLINGS.0 | WS_CLIPCHILDREN.0;
    let new_ex_style =
        (cur_ex_style & !WS_EX_APPWINDOW.0) | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0;
    (new_style, new_ex_style)
}

fn apply_overlay_tool_popup_style(hwnd: windows::Win32::Foundation::HWND) -> bool {
    // SAFETY: Updates window styles on our own uniquely titled overlay HWND so tiling WMs
    // treat it as an unmanaged fullscreen overlay rather than a tileable application window.
    unsafe {
        let cur_style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let cur_ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let (new_style, new_ex_style) = compute_overlay_window_styles(cur_style, cur_ex_style);
        if new_style != cur_style {
            let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, new_style as isize);
        }
        if new_ex_style != cur_ex_style {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex_style as isize);
        }
        new_style != cur_style || new_ex_style != cur_ex_style
    }
}

/// Cloaks, applies unmanaged tool-popup styles, and pre-sizes the overlay HWND before making it
/// visible so neither DWM nor tiling WMs (GlazeWM/komorebi) flash or shift it on Alt+O.
pub fn prepare_overlay_window_cloaked(bounds: ScreenRect) {
    set_overlay_cloaked(true);
    // SAFETY: Configures styles and physical bounds on our own overlay viewport while cloaked.
    unsafe {
        if let Ok(hwnd) = FindWindowW(None, w!("SnipToolOverlayViewport"))
            && !hwnd.is_invalid()
        {
            apply_overlay_tool_popup_style(hwnd);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
            );
        }
    }
}

pub fn hide_overlay_viewport(ctx: &egui::Context) {
    set_overlay_cloaked(true);
    ctx.send_viewport_cmd_to(overlay_viewport_id(), ViewportCommand::Visible(false));
}

fn initial_cursor_state(monitors: &[ScreenRect], fallback: ScreenRect) -> (ScreenPt, ScreenRect) {
    let mut pt = POINT::default();
    // SAFETY: Standard read-only Win32 cursor position query.
    if unsafe { GetCursorPos(&mut pt).is_ok() } {
        let cursor = ScreenPt { x: pt.x, y: pt.y };
        let mon = monitor_under_point(cursor, monitors, fallback).1;
        return (cursor, mon);
    }
    let mon = monitors.first().copied().unwrap_or(fallback);
    let center = ScreenPt {
        x: mon.x + mon.width / 2,
        y: mon.y + mon.height / 2,
    };
    (center, mon)
}

/// Clamps a resize handle's painted center strictly inside `clip_bounds` with margin so
/// full-monitor or seam-touching selections never bleed handles onto an adjacent monitor.
fn clamped_handle_center(
    handle: ResizeHandle,
    sel_logical: Rect,
    clip_bounds: Rect,
    half_w: f32,
    half_h: f32,
) -> Pos2 {
    let raw = handle.anchor_pos(sel_logical);
    let min_x = (clip_bounds.left() + half_w).min(clip_bounds.center().x);
    let max_x = (clip_bounds.right() - half_w).max(clip_bounds.center().x);
    let min_y = (clip_bounds.top() + half_h).min(clip_bounds.center().y);
    let max_y = (clip_bounds.bottom() - half_h).max(clip_bounds.center().y);
    Pos2::new(raw.x.clamp(min_x, max_x), raw.y.clamp(min_y, max_y))
}

pub(crate) fn paint_resize_handles(
    painter: &egui::Painter,
    sel_logical: Rect,
    clip_bounds: Rect,
    active_handle: Option<ResizeHandle>,
) {
    let clipped = painter.with_clip_rect(clip_bounds);
    let shadow_col = Color32::from_rgba_unmultiplied(0, 0, 0, 105);
    let glow_col = Color32::from_rgba_unmultiplied(255, 77, 46, 68);
    let show_h_edges = sel_logical.width() >= 48.0;
    let show_v_edges = sel_logical.height() >= 48.0;

    for handle in ResizeHandle::ALL {
        let is_active = active_handle == Some(handle);

        match handle {
            // 4 corners: sleek concentric optical circles (zero jagged stroke-ring seam)
            ResizeHandle::Nw | ResizeHandle::Ne | ResizeHandle::Se | ResizeHandle::Sw => {
                let outer_r = if is_active { 5.4 } else { 4.4 };
                let inner_r = if is_active { 3.4 } else { 2.8 };
                let pad = outer_r + 1.5;
                let center = clamped_handle_center(handle, sel_logical, clip_bounds, pad, pad);
                if is_active {
                    clipped.circle_filled(center, outer_r + 3.0, glow_col);
                } else {
                    clipped.circle_filled(center + Vec2::new(0.0, 0.8), outer_r + 1.4, shadow_col);
                }
                clipped.circle_filled(center, outer_r, SEL_ACCENT);
                clipped.circle_filled(center, inner_r, Color32::WHITE);
            }
            // Edge midpoints: crisp horizontal (N/S) or vertical (E/W) pill grips
            ResizeHandle::N | ResizeHandle::S | ResizeHandle::E | ResizeHandle::W => {
                let horiz = matches!(handle, ResizeHandle::N | ResizeHandle::S);
                if (horiz && !show_h_edges) || (!horiz && !show_v_edges) {
                    continue;
                }
                let (long, short) = if is_active { (18.0, 5.6) } else { (14.0, 4.6) };
                let size = if horiz { Vec2::new(long, short) } else { Vec2::new(short, long) };
                let center = clamped_handle_center(
                    handle,
                    sel_logical,
                    clip_bounds,
                    size.x * 0.5 + 1.5,
                    size.y * 0.5 + 1.5,
                );
                let pill = Rect::from_center_size(center, size);
                if is_active {
                    clipped.rect_filled(pill.expand(2.5), CornerRadius::same(5), glow_col);
                } else {
                    clipped.rect_filled(
                        pill.translate(Vec2::new(0.0, 0.8)).expand(1.0),
                        CornerRadius::same(4),
                        shadow_col,
                    );
                }
                clipped.rect_filled(pill, CornerRadius::same(3), SEL_ACCENT);
                clipped.rect_filled(pill.shrink(1.25), CornerRadius::same(2), Color32::WHITE);
            }
        }
    }
}

fn handle_cursor(handle: ResizeHandle) -> CursorIcon {
    match handle {
        ResizeHandle::Nw | ResizeHandle::Se => CursorIcon::ResizeNwSe,
        ResizeHandle::Ne | ResizeHandle::Sw => CursorIcon::ResizeNeSw,
        ResizeHandle::N | ResizeHandle::S => CursorIcon::ResizeVertical,
        ResizeHandle::E | ResizeHandle::W => CursorIcon::ResizeHorizontal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_and_active_overlay_builders_never_trigger_window_recreation() {
        let mut hidden = SnipOverlaySession::hidden_viewport_builder();
        let active = SnipOverlaySession::active_viewport_builder();

        let (cmds, recreate_to_active) = hidden.patch(active.clone());
        assert!(
            !recreate_to_active,
            "switching overlay viewport from hidden to active must never recreate the native window"
        );
        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                ViewportCommand::OuterPosition(_) | ViewportCommand::InnerSize(_)
            )),
            "active overlay builder must not emit DPI-skewed winit OuterPosition/InnerSize commands"
        );

        let mut active_builder = active;
        let (hide_cmds, recreate_to_hidden) =
            active_builder.patch(SnipOverlaySession::hidden_viewport_builder());
        assert!(
            !recreate_to_hidden,
            "switching overlay viewport from active to hidden must never recreate the native window"
        );
        assert!(
            !hide_cmds
                .iter()
                .any(|c| matches!(c, ViewportCommand::InnerSize(_))),
            "hiding overlay must preserve HWND size so subsequent Alt+O triggers never jump"
        );
    }

    #[test]
    fn gl_canvas_sync_check_tolerates_dpi_rounding_and_rejects_stale_sizes() {
        let expected = ScreenRect {
            x: -1080,
            y: 0,
            width: 3960,
            height: 1920,
        };
        // Exact match at 1.25 DPI (Monitor 2)
        let exact = Rect::from_min_size(Pos2::ZERO, Vec2::new(3960.0 / 1.25, 1920.0 / 1.25));
        assert!(is_gl_canvas_synced(exact, 1.25, expected));

        // Stale 1x1 or primary-only size must be rejected so overlay stays cloaked
        let stale_primary = Rect::from_min_size(Pos2::ZERO, Vec2::new(2880.0 / 1.75, 1800.0 / 1.75));
        assert!(!is_gl_canvas_synced(stale_primary, 1.25, expected));
        assert!(!is_gl_canvas_synced(stale_primary, 1.75, expected));
    }

    #[test]
    fn overlay_styles_mark_tool_popup_and_strip_tileable_overlapped_flags() {
        let winit_default_style =
            WS_CAPTION.0 | WS_THICKFRAME.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0;
        let winit_default_ex = WS_EX_APPWINDOW.0;

        let (style, ex) = compute_overlay_window_styles(winit_default_style, winit_default_ex);
        assert_ne!(style & WS_POPUP.0, 0, "must set WS_POPUP");
        assert_eq!(style & WS_CAPTION.0, 0, "must clear WS_CAPTION");
        assert_eq!(style & WS_THICKFRAME.0, 0, "must clear WS_THICKFRAME");
        assert_eq!(style & WS_SYSMENU.0, 0, "must clear WS_SYSMENU");
        assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0, "must set WS_EX_TOOLWINDOW");
        assert_ne!(ex & WS_EX_TOPMOST.0, 0, "must set WS_EX_TOPMOST");
        assert_eq!(ex & WS_EX_APPWINDOW.0, 0, "must clear WS_EX_APPWINDOW");
    }

    #[test]
    fn overlay_uv_maps_exact_physical_subregion_on_mixed_dpi_dual_monitors() {
        let virtual_desktop = ScreenRect {
            x: -1080,
            y: 0,
            width: 3960,
            height: 1920,
        };
        // Full virtual desktop match -> exact 0..1 UVs
        let full = compute_overlay_uv(virtual_desktop, virtual_desktop);
        assert_eq!(full, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)));

        // If OS temporarily clamped window to primary monitor (0, 0, 2880, 1800),
        // UV must start at 1080/3960 so Monitor 2 never bleeds onto Monitor 1.
        let primary_only = ScreenRect {
            x: 0,
            y: 0,
            width: 2880,
            height: 1800,
        };
        let sub = compute_overlay_uv(primary_only, virtual_desktop);
        assert!((sub.min.x - (1080.0 / 3960.0)).abs() < 1e-5);
        assert!((sub.max.x - 1.0).abs() < 1e-5);
        assert!((sub.min.y - 0.0).abs() < 1e-5);
        assert!((sub.max.y - (1800.0 / 1920.0)).abs() < 1e-5);
    }

    fn make_test_session(
        ctx: &egui::Context,
        monitors: Vec<ScreenRect>,
        windows: Vec<WindowCandidate>,
        mode: SnipMode,
    ) -> SnipOverlaySession {
        let bounds = ScreenRect {
            x: 0,
            y: 0,
            width: 320,
            height: 180,
        };
        let capture = VirtualScreenCapture {
            origin_x: bounds.x,
            origin_y: bounds.y,
            width: bounds.width,
            height: bounds.height,
            bgra: vec![0u8; (bounds.width * bounds.height * 4) as usize],
        };
        let mut session = SnipOverlaySession::new(ctx, capture, mode, RecordSettings::default());
        session.monitor_infos = monitors
            .iter()
            .enumerate()
            .map(|(i, &rect)| MonitorInfo {
                rect,
                hmonitor: (i + 1) as isize,
            })
            .collect();
        session.monitors = monitors;
        session.windows = windows;
        session.window_phys_rect = bounds;
        session.active_idle_monitor = session.monitors.first().copied().unwrap_or(bounds);
        session.last_cursor_phys = ScreenPt { x: 50, y: 50 };
        session
    }

    #[test]
    fn corner_drag_uses_press_and_release_positions_when_events_share_a_frame() {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for (start, end, released) in [
            (Pos2::ZERO, Pos2::ZERO, true),
            (Pos2::ZERO, Pos2::new(80.0, 60.0), false),
            (Pos2::new(319.0, 0.0), Pos2::new(239.0, 60.0), true),
        ] {
            let ctx = egui::Context::default();
            let mut session = make_test_session(&ctx, vec![], vec![], SnipMode::QuickCopy);
            let bounds = session.capture.bounds();
            let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(320.0, 180.0));
            let mut events = vec![button(start, true), egui::Event::PointerMoved(end)];
            if released {
                events.push(button(end, false));
                events.push(egui::Event::PointerMoved(Pos2::new(150.0, 100.0)));
            }
            let raw = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut outcome = None;
            let mut out = ctx.run_ui(raw, |ui| {
                let response = ui.allocate_rect(canvas, Sense::click_and_drag());
                outcome = session.handle_pointer(ui.ctx(), &response, canvas, bounds, None);
            });
            out.textures_delta.clear();
            let command = match outcome {
                Some(KeyOutcome::Command(c)) => Some(c),
                _ => None,
            };
            if start == end {
                assert_eq!(command, None);
                assert_eq!(session.stage, OverlayStage::Idle);
                continue;
            }
            assert_eq!(
                session.stage.selection_rect(),
                Some(ScreenRect {
                    x: start.x.min(end.x) as i32,
                    y: 0,
                    width: 80,
                    height: 60,
                })
            );
            assert_eq!(command, released.then_some(SnipCommand::CopyImage));
        }
    }

    fn press_key(
        ctx: &egui::Context,
        session: &mut SnipOverlaySession,
        key: Key,
        modifiers: Modifiers,
    ) -> Option<SnipCommand> {
        let mut outcome = None;
        let raw = egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                },
            ],
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            outcome = session.handle_keyboard(ui.ctx());
            let _ = render_capture_mode_bar(
                ui,
                session.intent,
                session.capture_shape,
                session.monitors.len().max(1),
                &session.record_settings,
                session.record_settings_open,
            );
        });
        out.textures_delta.clear();
        match outcome {
            Some(KeyOutcome::Command(c)) => Some(c),
            _ => None,
        }
    }

    fn press_key_raw(
        ctx: &egui::Context,
        session: &mut SnipOverlaySession,
        key: Key,
        modifiers: Modifiers,
    ) -> Option<KeyOutcome> {
        let mut outcome = None;
        let raw = egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                },
            ],
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            outcome = session.handle_keyboard(ui.ctx());
            let _ = render_capture_mode_bar(
                ui,
                session.intent,
                session.capture_shape,
                session.monitors.len().max(1),
                &session.record_settings,
                session.record_settings_open,
            );
        });
        out.textures_delta.clear();
        outcome
    }

    #[test]
    fn switching_between_still_and_record_preserves_selection_and_clears_tools() {
        let ctx = egui::Context::default();
        let mon1 = ScreenRect {
            x: 0,
            y: 0,
            width: 160,
            height: 180,
        };
        let mon2 = ScreenRect {
            x: 160,
            y: 0,
            width: 160,
            height: 180,
        };
        let bounds = ScreenRect {
            x: 0,
            y: 0,
            width: 320,
            height: 180,
        };
        let mut session = make_test_session(&ctx, vec![mon1, mon2], vec![], SnipMode::Interactive);
        session.capture_shape = CaptureShape::AllDisplays;
        session.active_tool = Some(AnnotationTool::Arrow);
        let sel = ScreenRect {
            x: 40,
            y: 30,
            width: 150,
            height: 90,
        };
        session.stage = OverlayStage::Adjusting {
            rect: sel,
            drag: None,
        };
        assert!(session.settled_selection().is_some());

        // Press R in Still Adjusting -> switches to Record, clears tool, converts AllDisplays -> FullScreen, clamps to mon1
        assert!(press_key_raw(&ctx, &mut session, Key::R, Modifiers::NONE).is_none());
        assert!(session.is_record_intent());
        assert_eq!(session.active_tool, None);
        assert_eq!(session.capture_shape, CaptureShape::FullScreen);
        assert_eq!(
            session.stage.selection_rect(),
            Some(ScreenRect {
                x: 40,
                y: 30,
                width: 120,
                height: 90,
            })
        );
        assert_eq!(
            session.settled_selection(),
            None,
            "image prefetch must be disabled in Record intent"
        );

        // Switching back to Still preserves the selection
        session.set_intent(OverlayIntent::Still, bounds);
        assert!(!session.is_record_intent());
        assert_eq!(
            session.stage.selection_rect(),
            Some(ScreenRect {
                x: 40,
                y: 30,
                width: 120,
                height: 90,
            })
        );
    }

    #[test]
    fn tab_in_record_intent_skips_all_displays_on_multi_monitor() {
        let ctx = egui::Context::default();
        let mon1 = ScreenRect {
            x: 0,
            y: 0,
            width: 160,
            height: 180,
        };
        let mon2 = ScreenRect {
            x: 160,
            y: 0,
            width: 160,
            height: 180,
        };
        let mut session = make_test_session(&ctx, vec![mon1, mon2], vec![], SnipMode::Record);
        assert!(session.is_record_intent());
        assert_eq!(session.capture_shape, CaptureShape::Area);

        assert_eq!(press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE), None);
        assert_eq!(session.capture_shape, CaptureShape::Window);
        assert_eq!(press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE), None);
        assert_eq!(session.capture_shape, CaptureShape::FullScreen);
        assert_eq!(press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE), None);
        assert_eq!(session.capture_shape, CaptureShape::Area);
    }

    #[test]
    fn record_window_click_never_falls_back_to_monitor_and_builds_targets() {
        let ctx = egui::Context::default();
        let mon = ScreenRect {
            x: 0,
            y: 0,
            width: 320,
            height: 180,
        };
        let win = WindowCandidate {
            hwnd: 777,
            rect: ScreenRect {
                x: 20,
                y: 20,
                width: 120,
                height: 90,
            },
            title: "Demo App".to_string(),
        };
        let mut session = make_test_session(&ctx, vec![mon], vec![win.clone()], SnipMode::Record);
        session.capture_shape = CaptureShape::Window;

        // Cursor outside any window -> must NOT lock monitor!
        session.last_cursor_phys = ScreenPt { x: 250, y: 150 };
        assert!(session.try_click_shape_target(session.last_cursor_phys, mon).is_none());
        assert_eq!(session.stage, OverlayStage::Idle);
        assert!(session.record_hint.is_some());

        // Cursor inside window -> locks window and builds RecordTarget::Window
        session.last_cursor_phys = ScreenPt { x: 50, y: 50 };
        assert!(session.try_click_shape_target(session.last_cursor_phys, mon).is_none());
        assert_eq!(session.stage.selection_rect(), Some(win.rect));
        let req = session.build_record_request(mon).expect("window record request");
        assert_eq!(
            req.target,
            RecordTarget::Window {
                hwnd: 777,
                title: "Demo App".to_string(),
                initial_rect: win.rect,
                monitor_rect: mon,
            }
        );

        // Switching Record -> Still -> Record without editing geometry preserves Window target (A8)
        session.set_intent(OverlayIntent::Still, mon);
        session.set_intent(OverlayIntent::Record, mon);
        let req_after_toggle = session.build_record_request(mon).expect("preserved window target");
        assert_eq!(
            req_after_toggle.target,
            RecordTarget::Window {
                hwnd: 777,
                title: "Demo App".to_string(),
                initial_rect: win.rect,
                monitor_rect: mon,
            }
        );

        // Clicking empty desktop while window is locked does NOT silently turn Window into Area (A8)
        assert!(session.try_click_shape_target(ScreenPt { x: 280, y: 150 }, mon).is_none());
        let req_after_miss = session.build_record_request(mon).expect("still window target");
        assert!(matches!(req_after_miss.target, RecordTarget::Window { hwnd: 777, .. }));

        // Too-small area (< 64px) is rejected rather than silently expanding beyond selection
        let too_small = ScreenRect {
            x: 10,
            y: 10,
            width: 101,
            height: 31,
        };
        assert!(session.build_record_target(too_small, mon).is_none());

        // Valid odd-dimension area floors to even dimensions on the target monitor
        let odd_area = ScreenRect {
            x: 10,
            y: 10,
            width: 101,
            height: 75,
        };
        let target = session
            .build_record_target(odd_area, mon)
            .expect("area record target");
        assert_eq!(
            target,
            RecordTarget::Area {
                hmonitor: 1,
                monitor_rect: mon,
                crop_phys: ScreenRect {
                    x: 10,
                    y: 10,
                    width: 100,
                    height: 74,
                },
            }
        );

        // Fullscreen click locks Display target
        session.stage = OverlayStage::Idle;
        session.capture_shape = CaptureShape::FullScreen;
        assert!(session.try_click_shape_target(ScreenPt { x: 50, y: 50 }, mon).is_none());
        let mon_req = session.build_record_request(mon).expect("display record request");
        assert_eq!(
            mon_req.target,
            RecordTarget::Display {
                hmonitor: 1,
                monitor_rect: mon,
            }
        );
    }

    #[test]
    fn tab_cycles_capture_modes_without_auto_locking_single_monitor_fullscreen() {
        let ctx = egui::Context::default();
        let mon = ScreenRect {
            x: 0,
            y: 0,
            width: 320,
            height: 180,
        };
        let mut session = make_test_session(&ctx, vec![mon], vec![], SnipMode::QuickCopy);
        assert_eq!(session.capture_shape, CaptureShape::Area);

        // Tab: Area -> Window
        assert_eq!(press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE), None);
        assert_eq!(session.capture_shape, CaptureShape::Window);
        assert_eq!(session.stage, OverlayStage::Idle);
        assert_eq!(
            ctx.memory(|m| m.focused()),
            None,
            "Tab must not move egui keyboard focus onto mode-bar buttons"
        );

        // Tab: Window -> FullScreen (must preview in Idle, NOT auto-copy/lock on QuickCopy!)
        assert_eq!(press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE), None);
        assert_eq!(session.capture_shape, CaptureShape::FullScreen);
        assert_eq!(session.stage, OverlayStage::Idle);

        // Alt+Tab must NOT change capture mode
        assert_eq!(press_key(&ctx, &mut session, Key::Tab, Modifiers::ALT), None);
        assert_eq!(session.capture_shape, CaptureShape::FullScreen);

        // Tab: FullScreen -> Area (wraps on single monitor)
        assert_eq!(press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE), None);
        assert_eq!(session.capture_shape, CaptureShape::Area);

        // Shift+Tab: Area -> FullScreen, then Enter confirms QuickCopy
        assert_eq!(
            press_key(&ctx, &mut session, Key::Tab, Modifiers::SHIFT),
            None
        );
        assert_eq!(session.capture_shape, CaptureShape::FullScreen);
        assert_eq!(
            press_key(&ctx, &mut session, Key::Enter, Modifiers::NONE),
            Some(SnipCommand::CopyImage)
        );
        assert_eq!(session.stage.selection_rect(), Some(mon));
    }

    #[test]
    fn tab_includes_all_displays_on_multi_monitor_and_enter_captures_window() {
        let ctx = egui::Context::default();
        let mon1 = ScreenRect {
            x: 0,
            y: 0,
            width: 160,
            height: 180,
        };
        let mon2 = ScreenRect {
            x: 160,
            y: 0,
            width: 160,
            height: 180,
        };
        let win = WindowCandidate {
            hwnd: 101,
            rect: ScreenRect {
                x: 20,
                y: 20,
                width: 100,
                height: 80,
            },
            title: "Editor".to_string(),
        };
        let mut session = make_test_session(
            &ctx,
            vec![mon1, mon2],
            vec![win.clone()],
            SnipMode::Interactive,
        );

        // Area -> Window -> FullScreen -> AllDisplays -> Area
        assert_eq!(press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE), None);
        assert_eq!(session.capture_shape, CaptureShape::Window);
        assert_eq!(press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE), None);
        assert_eq!(session.capture_shape, CaptureShape::FullScreen);
        assert_eq!(press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE), None);
        assert_eq!(session.capture_shape, CaptureShape::AllDisplays);
        assert_eq!(press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE), None);
        assert_eq!(session.capture_shape, CaptureShape::Area);

        // Tab to Window and press Enter -> locks the window under last_cursor_phys
        assert_eq!(press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE), None);
        assert_eq!(session.capture_shape, CaptureShape::Window);
        assert_eq!(
            press_key(&ctx, &mut session, Key::Enter, Modifiers::NONE),
            None
        );
        assert_eq!(session.stage.selection_rect(), Some(win.rect));
    }

    #[test]
    fn clamped_handle_center_keeps_full_monitor_handles_off_second_monitor() {
        let mon1 = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1920.0, 1080.0));
        let half_w = 5.9;
        let half_h = 5.9;
        for handle in [ResizeHandle::Ne, ResizeHandle::E, ResizeHandle::Se] {
            let c = clamped_handle_center(handle, mon1, mon1, half_w, half_h);
            assert!(
                c.x + half_w <= mon1.right() + 0.01,
                "handle {handle:?} bled past mon1 right edge: x={}, right={}",
                c.x,
                mon1.right()
            );
            assert!(c.y - half_h >= mon1.top() - 0.01);
            assert!(c.y + half_h <= mon1.bottom() + 0.01);
        }
    }
}
