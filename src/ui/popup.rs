use crate::capture::{capture_virtual_screen, CroppedImage, ScreenRect};
use crate::clipboard;
use crate::config::{self, AppConfig, ProviderMode};
use crate::ocr_format::{self, SmartFormatKind};
use crate::pin::PinManager;
use crate::prefetch::{ActionAttach, OcrAttach, PrefetchManager};
use crate::providers::byok_ai::strip_outer_code_fence;
use crate::providers::{
    build_http_client, try_build_http_client, SnipAction, SnipError, SnipOutput,
};
use crate::snip::save;
use crate::snip::{
    execute_snip_command, hide_overlay_viewport, overlay_viewport_id,
    prepare_overlay_window_cloaked, ActionOutcome, SnipCommand, SnipMode, SnipOverlayResult,
    SnipOverlaySession,
};
use crate::ssh_tunnel::SshTunnelManager;
use crate::ui::popup_view;
use crate::ui::theme;
use crate::ui::tray::TrayController;
use crate::ui::window;
use crate::ui::{EguiContextSlot, UiEvent};
use egui::{Key, Modifiers, Pos2, Vec2, ViewportCommand};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) const POPUP_WIDTH: f32 = 400.0;
pub(crate) const POPUP_HEIGHT_MAX_RESULT: f32 = 520.0;
pub(crate) const TOAST_WIDTH: f32 = 360.0;
pub(crate) const TOAST_HEIGHT: f32 = 64.0;
const POPUP_HEIGHT_LOADING: f32 = 96.0;
const FOCUS_GRACE_PERIOD: Duration = Duration::from_millis(380);
const TOAST_AUTO_DISMISS: Duration = Duration::from_secs(3);
const POPUP_HIDE_CAPTURE_DELAY: Duration = Duration::from_millis(55);
pub(crate) const COPY_FEEDBACK_DURATION: Duration = Duration::from_millis(1600);

pub(crate) enum ToastKind {
    Ready {
        hotkey: String,
        override_print_screen: bool,
    },
    CopiedImage {
        cropped: CroppedImage,
        thumb: Option<egui::TextureHandle>,
    },
    #[allow(dead_code)]
    CopiedText {
        line_count: usize,
        preview: String,
    },
    Notice {
        title: String,
        message: String,
        is_warning: bool,
    },
}

pub(crate) enum PopupContent {
    Hidden,
    Loading {
        action: SnipAction,
    },
    Result {
        output: SnipOutput,
        is_streaming: bool,
    },
    Ocr {
        text: String,
        raw_text: String,
        format_kind: Option<SmartFormatKind>,
        format_badge: Option<&'static str>,
        ai_enhancing: bool,
        user_edited: bool,
        is_formatted_view: bool,
    },
    Error {
        title: String,
        message: String,
    },
    Toast {
        kind: ToastKind,
        total: Duration,
        remaining: Duration,
        last_tick: Instant,
    },
}

pub struct SnipPopupApp {
    pub(crate) config: AppConfig,
    config_path: PathBuf,
    ui_tx: Sender<UiEvent>,
    ui_rx: Receiver<UiEvent>,
    egui_slot: EguiContextSlot,
    tokio_handle: tokio::runtime::Handle,
    http: reqwest::Client,
    ssh_tunnel: SshTunnelManager,
    tray_controller: TrayController,

    snip_overlay: Option<SnipOverlaySession>,
    pins: PinManager,
    prefetch: PrefetchManager,
    overlay_vp_registered: bool,
    pending_capture: Option<(SnipMode, Instant)>,
    visible: bool,
    dwm_styled: bool,
    popup_cloaked: bool,
    popup_cloak_frames: u8,
    pub(crate) current_height: f32,
    pub(crate) pinned: bool,
    pub(crate) ocr_expanded: bool,
    was_focused: bool,
    opened_at: Instant,
    pub(crate) copied_at: Option<Instant>,
    pub(crate) ocr_copied_at: Option<Instant>,

    pub(crate) request_id: u64,
    ocr_copy_request_id: u64,
    pub(crate) active_action: SnipAction,
    pub(crate) last_crop: Option<(CroppedImage, u64)>,
    pub(crate) content: PopupContent,
    pub(crate) followup_input: String,
}

impl SnipPopupApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: AppConfig,
        config_path: PathBuf,
        ui_tx: Sender<UiEvent>,
        ui_rx: Receiver<UiEvent>,
        egui_slot: EguiContextSlot,
        tokio_handle: tokio::runtime::Handle,
        tray_controller: TrayController,
    ) -> Self {
        Self::with_context(
            &cc.egui_ctx,
            config,
            config_path,
            ui_tx,
            ui_rx,
            egui_slot,
            tokio_handle,
            tray_controller,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_for_test(
        ctx: &egui::Context,
        config: AppConfig,
        config_path: PathBuf,
        ui_tx: Sender<UiEvent>,
        ui_rx: Receiver<UiEvent>,
        egui_slot: EguiContextSlot,
        tokio_handle: tokio::runtime::Handle,
        tray_controller: TrayController,
    ) -> Self {
        Self::with_context(
            ctx,
            config,
            config_path,
            ui_tx,
            ui_rx,
            egui_slot,
            tokio_handle,
            tray_controller,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with_context(
        ctx: &egui::Context,
        config: AppConfig,
        config_path: PathBuf,
        ui_tx: Sender<UiEvent>,
        ui_rx: Receiver<UiEvent>,
        egui_slot: EguiContextSlot,
        tokio_handle: tokio::runtime::Handle,
        tray_controller: TrayController,
    ) -> Self {
        theme::apply_theme(ctx);
        let _ = egui_slot.set(ctx.clone());
        window::set_popup_cloaked(true);

        let mut ssh_tunnel = SshTunnelManager::new();
        if let Err(err) = ssh_tunnel.sync(config.ssh_tunnel.as_ref()) {
            log::warn!("Failed to start managed SSH tunnel at startup: {err}");
            let _ = ui_tx.send(UiEvent::ShowToast {
                title: "SSH Proxy Error".to_string(),
                message: err.to_string(),
                is_warning: true,
            });
        }
        let http = build_http_client(config.effective_proxy().as_deref());

        Self {
            config,
            config_path,
            ui_tx,
            ui_rx,
            egui_slot,
            tokio_handle,
            http,
            ssh_tunnel,
            tray_controller,
            snip_overlay: None,
            pins: PinManager::default(),
            prefetch: PrefetchManager::new(),
            overlay_vp_registered: false,
            pending_capture: None,
            visible: false,
            dwm_styled: false,
            popup_cloaked: false,
            popup_cloak_frames: 0,
            current_height: 160.0,
            pinned: false,
            ocr_expanded: false,
            was_focused: false,
            opened_at: Instant::now(),
            copied_at: None,
            ocr_copied_at: None,
            request_id: 0,
            ocr_copy_request_id: 0,
            active_action: SnipAction::Translate,
            last_crop: None,
            content: PopupContent::Hidden,
            followup_input: String::new(),
        }
    }

    fn apply_dwm_styling_once(&mut self) {
        if !self.dwm_styled && window::apply_popup_dwm_styling() {
            self.dwm_styled = true;
        }
    }

    pub(crate) fn hide_popup(&mut self, ctx: &egui::Context) {
        self.visible = false;
        self.was_focused = false;
        self.popup_cloaked = false;
        self.popup_cloak_frames = 0;
        self.content = PopupContent::Hidden;
        self.prefetch.cancel_all();
        window::set_popup_cloaked(true);
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    fn show_popup_at(&mut self, ctx: &egui::Context, pos_logical: Pos2, size_logical: Vec2) {
        let was_visible = self.visible;
        let is_toast = matches!(self.content, PopupContent::Toast { .. });
        self.visible = true;
        self.was_focused = false;
        self.opened_at = Instant::now();
        self.current_height = size_logical.y;
        if !was_visible {
            // Keep HWND cloaked while Windows maps/resizes it and OpenGL swaps its first
            // dark frame so the user never sees a white flash before dark content renders.
            window::set_popup_cloaked(true);
            self.popup_cloaked = true;
            self.popup_cloak_frames = 0;
        }
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size_logical));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos_logical));
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        if !is_toast {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        let _ = window::apply_popup_dwm_styling();
        ctx.request_repaint();
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    /// Snaps popup window height to the exact measured height of rendered content (zero clipping, zero dead void).
    pub(crate) fn sync_measured_height(&mut self, ctx: &egui::Context, measured_total_h: f32) {
        let target = measured_total_h.clamp(84.0, POPUP_HEIGHT_MAX_RESULT);
        if (target - self.current_height).abs() > 3.0 {
            self.current_height = target;
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(POPUP_WIDTH, target)));
            ctx.request_repaint();
        }
    }

    fn compute_popup_pos(
        &self,
        ctx: &egui::Context,
        anchor: Option<ScreenRect>,
        height: f32,
    ) -> Pos2 {
        window::compute_popup_pos(ctx, anchor, height)
    }

    pub(crate) fn trigger_snip_overlay(&mut self, ctx: &egui::Context) {
        self.request_snip(ctx, SnipMode::Interactive);
    }

    pub(crate) fn open_config(&self) {
        window::open_path_in_shell(&self.config_path);
    }

    fn request_snip(&mut self, ctx: &egui::Context, mode: SnipMode) {
        if self.snip_overlay.is_some() || self.pending_capture.is_some() {
            log::info!("Snip overlay already active or pending; ignoring duplicate trigger");
            return;
        }
        log::info!("Requesting snip overlay (mode={mode:?}, visible={})", self.visible);
        if self.visible {
            self.hide_popup(ctx);
            self.pending_capture = Some((mode, Instant::now() + POPUP_HIDE_CAPTURE_DELAY));
            ctx.request_repaint_after(POPUP_HIDE_CAPTURE_DELAY);
        } else if !self.overlay_vp_registered {
            self.pending_capture = Some((mode, Instant::now() + Duration::from_millis(30)));
            ctx.request_repaint_after(Duration::from_millis(30));
        } else {
            self.start_snip_overlay_now(ctx, mode);
        }
    }

    fn poll_pending_capture(&mut self, ctx: &egui::Context) {
        let Some((mode, ready_at)) = self.pending_capture else {
            return;
        };
        let now = Instant::now();
        if now < ready_at {
            ctx.request_repaint_after(ready_at.saturating_duration_since(now));
            return;
        }
        if !self.overlay_vp_registered {
            ctx.request_repaint_after(Duration::from_millis(20));
            return;
        }
        self.pending_capture = None;
        self.start_snip_overlay_now(ctx, mode);
    }

    fn start_snip_overlay_now(&mut self, ctx: &egui::Context, mode: SnipMode) {
        self.prefetch.cancel_all();
        if let Ok(latest) = config::load_or_create_at(&self.config_path) {
            self.config = latest;
        }
        match capture_virtual_screen() {
            Ok(capture) => {
                let b = capture.bounds();
                // Cloak + pre-size overlay HWND in exact physical pixels before showing so Windows
                // never flashes white and mixed-DPI winit logical commands never shift Monitor 2
                // onto Monitor 1.
                prepare_overlay_window_cloaked(b);
                let session = SnipOverlaySession::new(ctx, capture, mode);
                self.snip_overlay = Some(session);
                let vp = overlay_viewport_id();
                ctx.send_viewport_cmd_to(vp, ViewportCommand::Visible(true));
                ctx.request_repaint();
            }
            Err(err) => {
                log::error!("Snip capture failed: {err}");
                self.show_toast(ctx, "Capture Error", err.to_string(), true, None);
            }
        }
    }

    fn show_toast(
        &mut self,
        ctx: &egui::Context,
        title: impl Into<String>,
        message: impl Into<String>,
        is_warning: bool,
        anchor: Option<ScreenRect>,
    ) {
        let total = Duration::from_secs(if is_warning { 6 } else { 3 });
        let title = title.into();
        let message = message.into();
        let h = if is_warning && (message.contains('\n') || message.chars().count() > 48) {
            80.0
        } else {
            TOAST_HEIGHT
        };
        self.content = PopupContent::Toast {
            kind: ToastKind::Notice {
                title,
                message,
                is_warning,
            },
            total,
            remaining: total,
            last_tick: Instant::now(),
        };
        let pos = window::compute_toast_pos(ctx, anchor, TOAST_WIDTH, h);
        self.show_popup_at(ctx, pos, Vec2::new(TOAST_WIDTH, h));
    }

    fn show_ready_toast(
        &mut self,
        ctx: &egui::Context,
        hotkey: String,
        override_print_screen: bool,
    ) {
        let total = Duration::from_secs(4);
        self.content = PopupContent::Toast {
            kind: ToastKind::Ready {
                hotkey,
                override_print_screen,
            },
            total,
            remaining: total,
            last_tick: Instant::now(),
        };
        let pos = window::compute_toast_pos(ctx, None, TOAST_WIDTH, TOAST_HEIGHT);
        self.show_popup_at(ctx, pos, Vec2::new(TOAST_WIDTH, TOAST_HEIGHT));
    }

    fn show_copied_image_toast(&mut self, ctx: &egui::Context, cropped: CroppedImage) {
        let anchor = Some(cropped.screen_rect);
        let thumb = build_toast_thumbnail(ctx, &cropped);
        let total = TOAST_AUTO_DISMISS;
        self.content = PopupContent::Toast {
            kind: ToastKind::CopiedImage {
                cropped,
                thumb: Some(thumb),
            },
            total,
            remaining: total,
            last_tick: Instant::now(),
        };
        let pos = window::compute_toast_pos(ctx, anchor, TOAST_WIDTH, TOAST_HEIGHT);
        self.show_popup_at(ctx, pos, Vec2::new(TOAST_WIDTH, TOAST_HEIGHT));
    }

    pub(crate) fn pin_copied_toast_image(&mut self, ctx: &egui::Context) {
        let cropped = match &self.content {
            PopupContent::Toast {
                kind: ToastKind::CopiedImage { cropped, .. },
                ..
            } => Some(cropped.clone()),
            _ => None,
        };
        if let Some(img) = cropped {
            self.hide_popup(ctx);
            self.pins.add_pin(ctx, img);
        }
    }

    pub(crate) fn save_copied_toast_image(&mut self, ctx: &egui::Context) {
        let cropped = match &self.content {
            PopupContent::Toast {
                kind: ToastKind::CopiedImage { cropped, .. },
                ..
            } => Some(cropped.clone()),
            _ => None,
        };
        if let Some(img) = cropped {
            let anchor = Some(img.screen_rect);
            match crate::capture::encode_rgba_to_png(img.width, img.height, &img.rgba)
                .map_err(|e| e.to_string())
                .and_then(|png| {
                    save::save_png_bytes(self.config.save_dir.as_deref(), &png)
                        .map_err(|e| e.to_string())
                }) {
                Ok(path) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    self.show_toast(ctx, "Screenshot saved", name, false, anchor);
                }
                Err(err) => {
                    self.show_toast(ctx, "Save failed", err, true, anchor);
                }
            }
        }
    }

    fn handle_overlay_result(&mut self, ctx: &egui::Context, result: SnipOverlayResult) {
        match result {
            SnipOverlayResult::Cancelled => {
                self.prefetch.cancel_all();
            }
            SnipOverlayResult::DelayedRecapture { delay_secs, mode } => {
                self.prefetch.cancel_all();
                let delay = Duration::from_secs(u64::from(delay_secs));
                self.pending_capture = Some((mode, Instant::now() + delay));
                ctx.request_repaint_after(delay);
            }
            SnipOverlayResult::Completed {
                cropped,
                command,
                doc_revision,
            } => {
                self.execute_cropped_command(ctx, cropped, command, doc_revision);
            }
        }
    }

    fn present_ocr_result(
        &mut self,
        ctx: &egui::Context,
        screen_rect: ScreenRect,
        result: Result<String, String>,
    ) {
        let anchor = Some(screen_rect);
        let use_ai_ocr = self.config.mode == ProviderMode::Byok && self.config.has_byok_key();
        match result {
            Ok(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() && !use_ai_ocr {
                    self.show_toast(
                        ctx,
                        "No Text Detected",
                        "Try selecting a larger or higher-contrast region.",
                        false,
                        anchor,
                    );
                } else {
                    if !trimmed.is_empty() {
                        Self::copy_to_clipboard(ctx, trimmed);
                        self.copied_at = Some(Instant::now());
                    }
                    let detected_kind = (!trimmed.is_empty()).then(|| ocr_format::detect_kind(trimmed));
                    let formatted = if matches!(
                        detected_kind,
                        Some(SmartFormatKind::Json | SmartFormatKind::Code)
                    ) {
                        Some(ocr_format::smart_format(trimmed))
                    } else {
                        None
                    };
                    let (display_text, badge, is_formatted_view) = match formatted {
                        Some(res) => (res.text, Some(res.kind.label()), true),
                        None => (trimmed.to_string(), None, false),
                    };
                    if !display_text.is_empty() {
                        Self::copy_to_clipboard(ctx, &display_text);
                    }
                    let height = window::estimate_ocr_height(&display_text);
                    self.content = PopupContent::Ocr {
                        text: display_text,
                        raw_text: trimmed.to_string(),
                        format_kind: detected_kind,
                        format_badge: badge,
                        ai_enhancing: use_ai_ocr && self.last_crop.is_some(),
                        user_edited: false,
                        is_formatted_view,
                    };
                    let pos = self.compute_popup_pos(ctx, anchor, height);
                    self.show_popup_at(ctx, pos, Vec2::new(POPUP_WIDTH, height));
                    if use_ai_ocr {
                        self.start_ai_ocr_stream(ctx);
                    }
                }
            }
            Err(err) => {
                if use_ai_ocr && self.last_crop.is_some() {
                    let height = window::estimate_ocr_height("");
                    self.content = PopupContent::Ocr {
                        text: String::new(),
                        raw_text: String::new(),
                        format_kind: None,
                        format_badge: None,
                        ai_enhancing: true,
                        user_edited: false,
                        is_formatted_view: false,
                    };
                    let pos = self.compute_popup_pos(ctx, anchor, height);
                    self.show_popup_at(ctx, pos, Vec2::new(POPUP_WIDTH, height));
                    self.start_ai_ocr_stream(ctx);
                } else {
                    self.show_toast(ctx, "OCR Failed", err, true, anchor);
                }
            }
        }
    }

    /// Streams verbatim Vision AI OCR into the open OCR card so syntax-colored code and tricky
    /// backgrounds get near-100% character accuracy while still opening instantly at 0ms.
    fn start_ai_ocr_stream(&mut self, ctx: &egui::Context) {
        let Some((crop, doc_revision)) = self.last_crop.clone() else {
            return;
        };
        self.request_id = self.request_id.wrapping_add(1);
        let req_id = self.request_id;
        match self.prefetch.dispatch_or_attach_action(
            crop,
            doc_revision,
            SnipAction::Ocr,
            &self.config,
            &self.http,
            &self.tokio_handle,
            req_id,
            self.ui_tx.clone(),
            Arc::clone(&self.egui_slot),
        ) {
            ActionAttach::Ready(output) => {
                self.apply_ai_ocr_final(ctx, Ok(output));
            }
            ActionAttach::AttachedStreaming { text_so_far, .. } => {
                if !text_so_far.is_empty() {
                    self.apply_ai_ocr_delta(ctx, &text_so_far);
                }
            }
            ActionAttach::Miss => {}
        }
    }

    fn apply_ai_ocr_delta(&mut self, ctx: &egui::Context, raw_stream: &str) {
        let cleaned = strip_outer_code_fence(raw_stream);
        if cleaned.is_empty() {
            return;
        }
        if let PopupContent::Ocr {
            text,
            format_kind,
            ai_enhancing,
            user_edited,
            ..
        } = &mut self.content
        {
            if *user_edited {
                return;
            }
            *text = cleaned;
            *format_kind = Some(ocr_format::detect_kind(text));
            *ai_enhancing = true;
            let est_h = window::estimate_ocr_height(text);
            self.sync_measured_height(ctx, est_h);
            ctx.request_repaint();
        }
    }

    fn apply_ai_ocr_final(&mut self, ctx: &egui::Context, result: Result<SnipOutput, SnipError>) {
        let anchor = self.last_crop.as_ref().map(|(c, _)| c.screen_rect);
        let mut copy_payload: Option<String> = None;
        let mut show_no_text = false;

        if let PopupContent::Ocr {
            text,
            raw_text,
            format_kind,
            format_badge,
            ai_enhancing,
            user_edited,
            ..
        } = &mut self.content
        {
            *ai_enhancing = false;
            match result {
                Ok(output) if !output.primary_text.is_empty() => {
                    if !*user_edited {
                        *text = output.primary_text.clone();
                        *raw_text = output.primary_text.clone();
                        *format_kind = Some(ocr_format::detect_kind(text));
                        *format_badge = Some("AI OCR");
                        copy_payload = Some(output.primary_text);
                    }
                }
                Ok(_) | Err(_) => {
                    if text.trim().is_empty() {
                        show_no_text = true;
                    }
                }
            }
        }

        if show_no_text {
            self.show_toast(
                ctx,
                "No Text Detected",
                "Try selecting a larger or higher-contrast region.",
                false,
                anchor,
            );
            return;
        }
        if let Some(payload) = copy_payload {
            Self::copy_to_clipboard(ctx, &payload);
            self.copied_at = Some(Instant::now());
            let est_h = window::estimate_ocr_height(&payload);
            self.sync_measured_height(ctx, est_h);
        }
        ctx.request_repaint();
    }

    fn execute_cropped_command(
        &mut self,
        ctx: &egui::Context,
        cropped: CroppedImage,
        command: SnipCommand,
        doc_revision: u64,
    ) {
        if command == SnipCommand::OcrCopy {
            self.ocr_copy_request_id = self.ocr_copy_request_id.wrapping_add(1);
            let screen_rect = cropped.screen_rect;
            self.last_crop = Some((cropped.clone(), doc_revision));
            match self.prefetch.attach_or_take_ocr(
                screen_rect,
                doc_revision,
                self.ocr_copy_request_id,
                self.ui_tx.clone(),
                Arc::clone(&self.egui_slot),
            ) {
                OcrAttach::Ready(result) => {
                    self.present_ocr_result(ctx, screen_rect, result);
                    return;
                }
                OcrAttach::AttachedRunning => {
                    return;
                }
                OcrAttach::Miss => {}
            }
        } else if !matches!(command, SnipCommand::Translate | SnipCommand::ExplainCode) {
            self.prefetch.cancel_all();
        }

        match execute_snip_command(
            cropped,
            command,
            &self.config,
            &self.tokio_handle,
            self.ocr_copy_request_id,
            &self.ui_tx,
            &self.egui_slot,
        ) {
            ActionOutcome::None => {}
            ActionOutcome::CopiedImage(img) => {
                self.show_copied_image_toast(ctx, img);
            }
            ActionOutcome::PinImage(img) => {
                self.pins.add_pin(ctx, img);
            }
            ActionOutcome::Toast {
                title,
                message,
                is_warning,
            } => self.show_toast(ctx, title, message, is_warning, None),
            ActionOutcome::ProcessCrop { crop, action } => {
                self.last_crop = Some((crop, doc_revision));
                self.copied_at = None;
                self.ocr_copied_at = None;
                self.ocr_expanded = false;
                self.dispatch_processing(ctx, action, true);
            }
        }
    }

    fn render_overlay_viewport(&mut self, ctx: &egui::Context) {
        self.overlay_vp_registered = true;
        if self.snip_overlay.is_some() {
            let builder = self
                .snip_overlay
                .as_ref()
                .expect("checked is_some")
                .viewport_builder();
            let outcome = ctx.show_viewport_immediate(overlay_viewport_id(), builder, |ui, _| {
                self.snip_overlay.as_mut().and_then(|s| s.ui(ui))
            });
            if let Some(result) = outcome {
                self.snip_overlay = None;
                hide_overlay_viewport(ctx);
                self.handle_overlay_result(ctx, result);
            } else if let Some(ref overlay) = self.snip_overlay {
                // Speculatively pre-run local OCR (+ AI Translate/Explain when enabled) once
                // the selection settles so clicking any toolbar action is instant or live-streaming.
                let settled = overlay.settled_selection();
                let target_lang = self.config.normalized_target_language();
                if let Some(wait) = self.prefetch.observe_overlay_selection(
                    settled,
                    &target_lang,
                    Instant::now(),
                ) {
                    if wait.is_zero() {
                        if let Some((crop, rev)) = overlay.render_settled_crop() {
                            self.prefetch.start_speculative(
                                crop,
                                rev,
                                &self.config,
                                &self.http,
                                &self.tokio_handle,
                            );
                        }
                    } else {
                        ctx.request_repaint_after(wait);
                    }
                }
            }
        } else {
            ctx.show_viewport_immediate(
                overlay_viewport_id(),
                SnipOverlaySession::hidden_viewport_builder(),
                |_ui, _| {},
            );
        }
    }

    pub(crate) fn change_target_language(&mut self, ctx: &egui::Context, new_lang: &str) {
        if self.config.target_language.eq_ignore_ascii_case(new_lang) {
            return;
        }
        self.config.target_language = new_lang.to_string();
        if let Err(err) = self.config.save_to(&self.config_path) {
            log::warn!("Failed to persist updated target_language: {err}");
        }
        if self.last_crop.is_some() {
            self.dispatch_processing(ctx, self.active_action, false);
        }
    }

    pub(crate) fn dispatch_processing(
        &mut self,
        ctx: &egui::Context,
        action: SnipAction,
        reposition: bool,
    ) {
        let Some((crop, doc_revision)) = self.last_crop.clone() else {
            return;
        };

        self.request_id = self.request_id.wrapping_add(1);
        let req_id = self.request_id;
        self.active_action = action;

        let anchor = Some(crop.screen_rect);

        match self.prefetch.dispatch_or_attach_action(
            crop,
            doc_revision,
            action,
            &self.config,
            &self.http,
            &self.tokio_handle,
            req_id,
            self.ui_tx.clone(),
            Arc::clone(&self.egui_slot),
        ) {
            ActionAttach::Ready(output) => {
                // 0ms instant hit from speculative prefetch or per-region cache!
                self.ocr_expanded = output.primary_text.is_empty();
                let height = window::estimate_result_height(&output, self.ocr_expanded);
                self.content = PopupContent::Result {
                    output,
                    is_streaming: false,
                };
                if reposition || !self.visible {
                    let pos = self.compute_popup_pos(ctx, anchor, height);
                    self.show_popup_at(ctx, pos, Vec2::new(POPUP_WIDTH, height));
                } else {
                    self.current_height = height;
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
                        POPUP_WIDTH,
                        height,
                    )));
                    ctx.request_repaint();
                }
            }
            ActionAttach::AttachedStreaming {
                provider_label,
                text_so_far,
            } if !text_so_far.is_empty() => {
                let output = SnipOutput {
                    primary_text: text_so_far,
                    original_text: None,
                    detected_language: None,
                    provider_label,
                    warning: None,
                    is_markdown: action == SnipAction::ExplainCode,
                };
                let height = window::estimate_result_height(&output, false);
                self.content = PopupContent::Result {
                    output,
                    is_streaming: true,
                };
                if reposition || !self.visible {
                    let pos = self.compute_popup_pos(ctx, anchor, height);
                    self.show_popup_at(ctx, pos, Vec2::new(POPUP_WIDTH, height));
                } else {
                    self.current_height = height;
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
                        POPUP_WIDTH,
                        height,
                    )));
                    ctx.request_repaint();
                }
            }
            ActionAttach::AttachedStreaming { .. } | ActionAttach::Miss => {
                self.content = PopupContent::Loading { action };
                if reposition || !self.visible {
                    let pos = self.compute_popup_pos(ctx, anchor, POPUP_HEIGHT_LOADING);
                    self.show_popup_at(ctx, pos, Vec2::new(POPUP_WIDTH, POPUP_HEIGHT_LOADING));
                } else {
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
                        POPUP_WIDTH,
                        POPUP_HEIGHT_LOADING,
                    )));
                    ctx.request_repaint();
                }
            }
        }
    }

    fn process_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.ui_rx.try_recv() {
            match event {
                UiEvent::TriggerSnip(mode) => self.request_snip(ctx, mode),
                UiEvent::OcrCopyFinished {
                    request_id,
                    screen_rect,
                    result,
                } => {
                    if request_id != self.ocr_copy_request_id {
                        continue;
                    }
                    self.present_ocr_result(ctx, screen_rect, result);
                }
                UiEvent::ProcessingDelta {
                    request_id,
                    action,
                    provider_label,
                    text,
                } => {
                    if request_id != self.request_id {
                        continue;
                    }
                    if action == SnipAction::Ocr {
                        self.apply_ai_ocr_delta(ctx, &text);
                        continue;
                    }
                    self.active_action = action;
                    let anchor = self.last_crop.as_ref().map(|(c, _)| c.screen_rect);
                    let output = SnipOutput {
                        primary_text: text,
                        original_text: None,
                        detected_language: None,
                        provider_label,
                        warning: None,
                        is_markdown: action == SnipAction::ExplainCode,
                    };
                    let was_loading = matches!(self.content, PopupContent::Loading { .. });
                    let est_h = window::estimate_result_height(&output, false);
                    self.content = PopupContent::Result {
                        output,
                        is_streaming: true,
                    };
                    if !self.visible {
                        let pos = self.compute_popup_pos(ctx, anchor, est_h);
                        self.show_popup_at(ctx, pos, Vec2::new(POPUP_WIDTH, est_h));
                    } else if was_loading {
                        self.sync_measured_height(ctx, est_h);
                    }
                    ctx.request_repaint();
                }
                UiEvent::ProcessingFinished {
                    request_id,
                    action,
                    result,
                } => {
                    if request_id != self.request_id {
                        continue;
                    }
                    if action == SnipAction::Ocr {
                        self.apply_ai_ocr_final(ctx, result);
                        continue;
                    }
                    self.active_action = action;
                    let anchor = self.last_crop.as_ref().map(|(c, _)| c.screen_rect);
                    match result {
                        Ok(output) => {
                            self.ocr_expanded = output.primary_text.is_empty();
                            let height = window::estimate_result_height(&output, self.ocr_expanded);
                            let already_visible = self.visible;
                            self.content = PopupContent::Result {
                                output,
                                is_streaming: false,
                            };
                            if already_visible {
                                self.sync_measured_height(ctx, height);
                                ctx.request_repaint();
                            } else {
                                let pos = self.compute_popup_pos(ctx, anchor, height);
                                self.show_popup_at(ctx, pos, Vec2::new(POPUP_WIDTH, height));
                            }
                        }
                        Err(SnipError::NoTextDetected) => {
                            self.show_toast(
                                ctx,
                                "No text detected",
                                "Try selecting a slightly larger or clearer region.",
                                false,
                                anchor,
                            );
                        }
                        Err(SnipError::UnsupportedAction(msg)) => {
                            self.content = PopupContent::Error {
                                title: "API Key Required".to_string(),
                                message: msg,
                            };
                            let h = 176.0;
                            let pos = self.compute_popup_pos(ctx, anchor, h);
                            self.show_popup_at(ctx, pos, Vec2::new(POPUP_WIDTH, h));
                        }
                        Err(err) => {
                            self.content = PopupContent::Error {
                                title: "Couldn't Process Snip".to_string(),
                                message: err.to_string(),
                            };
                            let h = 176.0;
                            let pos = self.compute_popup_pos(ctx, anchor, h);
                            self.show_popup_at(ctx, pos, Vec2::new(POPUP_WIDTH, h));
                        }
                    }
                }
                UiEvent::ConfigUpdated { config, toast } => {
                    let mut warnings = Vec::new();
                    if let Err(err) = self.ssh_tunnel.sync(config.ssh_tunnel.as_ref()) {
                        log::warn!("SSH tunnel sync failed: {err}");
                        warnings.push(format!("SSH proxy error: {err}"));
                    }
                    let effective = config.effective_proxy();
                    match try_build_http_client(effective.as_deref()) {
                        Ok(client) => {
                            self.http = client;
                        }
                        Err(err) => {
                            log::warn!("Proxy configuration error on reload: {err}");
                            self.http = build_http_client(None);
                            warnings.push(format!("Proxy error: {err}"));
                        }
                    }
                    self.config = config;
                    self.prefetch.cancel_all();
                    let extra_warn = if warnings.is_empty() {
                        None
                    } else {
                        Some(warnings.join("\n"))
                    };
                    let final_toast = match (toast, extra_warn) {
                        (Some(existing), Some(pw)) => Some(format!("{existing}\n{pw}")),
                        (None, Some(pw)) => Some(pw),
                        (existing, None) => existing,
                    };
                    if let Some(msg) = final_toast {
                        let lower = msg.to_ascii_lowercase();
                        let is_warning = lower.contains("hotkey")
                            || lower.contains("proxy")
                            || lower.contains("auto-start");
                        let title = if lower.contains("hotkey") {
                            "Hotkey Conflict"
                        } else if is_warning {
                            "Config Warning"
                        } else {
                            "Config Reloaded"
                        };
                        self.show_toast(ctx, title, msg, is_warning, None);
                    }
                }
                UiEvent::ShowReadyToast {
                    hotkey,
                    override_print_screen,
                } => {
                    self.show_ready_toast(ctx, hotkey, override_print_screen);
                }
                UiEvent::ShowToast {
                    title,
                    message,
                    is_warning,
                } => {
                    self.show_toast(ctx, title, message, is_warning, None);
                }
                UiEvent::OpenConfigRequested(path) => {
                    window::open_path_in_shell(&path);
                }
                UiEvent::OpenScreenshotsFolder => {
                    match save::resolve_save_dir(self.config.save_dir.as_deref()) {
                        Ok(dir) => {
                            let _ = std::fs::create_dir_all(&dir);
                            window::open_path_in_shell(&dir);
                        }
                        Err(err) => self.show_toast(
                            ctx,
                            "Screenshots Folder",
                            err.to_string(),
                            true,
                            None,
                        ),
                    }
                }
                UiEvent::CloseAllPins => {
                    self.pins.close_all(ctx);
                }
                UiEvent::Quit => {
                    self.ssh_tunnel.stop();
                    self.pins.close_all(ctx);
                    self.tray_controller.request_shutdown();
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }

    pub(crate) fn copy_primary_result(&mut self, ctx: &egui::Context) {
        let payload = match &self.content {
            PopupContent::Result { output, .. } => {
                if !output.primary_text.is_empty() {
                    Some(output.primary_text.clone())
                } else {
                    output.original_text.clone()
                }
            }
            PopupContent::Ocr { text, .. } if !text.is_empty() => Some(text.clone()),
            _ => None,
        };
        if let Some(text) = payload {
            Self::copy_to_clipboard(ctx, &text);
            self.copied_at = Some(Instant::now());
        }
    }

    pub(crate) fn apply_smart_format_ocr(&mut self, ctx: &egui::Context) {
        let formatted_copy = if let PopupContent::Ocr {
            text,
            raw_text,
            format_kind,
            format_badge,
            is_formatted_view,
            user_edited,
            ..
        } = &mut self.content
        {
            let source = if *user_edited {
                text.as_str()
            } else {
                raw_text.as_str()
            };
            let res = ocr_format::smart_format(source);
            *text = res.text;
            *format_kind = Some(res.kind);
            *format_badge = Some(res.kind.label());
            *is_formatted_view = true;
            Some(text.clone())
        } else {
            None
        };
        if let Some(updated) = formatted_copy {
            if !updated.is_empty() {
                Self::copy_to_clipboard(ctx, &updated);
                self.copied_at = Some(Instant::now());
            }
            ctx.request_repaint();
        }
    }

    pub(crate) fn apply_join_ocr(&mut self, ctx: &egui::Context) {
        let joined_copy = if let PopupContent::Ocr {
            text,
            format_kind,
            format_badge,
            is_formatted_view,
            ..
        } = &mut self.content
        {
            *text = ocr_format::join_single_line(text);
            *format_kind = None;
            *format_badge = Some("1 Line");
            *is_formatted_view = false;
            Some(text.clone())
        } else {
            None
        };
        if let Some(updated) = joined_copy {
            if !updated.is_empty() {
                Self::copy_to_clipboard(ctx, &updated);
                self.copied_at = Some(Instant::now());
            }
            ctx.request_repaint();
        }
    }

    pub(crate) fn reset_ocr_text(&mut self, ctx: &egui::Context) {
        let reset_copy = if let PopupContent::Ocr {
            text,
            raw_text,
            format_kind,
            format_badge,
            user_edited,
            is_formatted_view,
            ..
        } = &mut self.content
        {
            *text = raw_text.clone();
            *format_kind = (!text.trim().is_empty()).then(|| ocr_format::detect_kind(text));
            *format_badge = None;
            *user_edited = false;
            *is_formatted_view = false;
            Some(text.clone())
        } else {
            None
        };
        if let Some(raw) = reset_copy {
            if !raw.is_empty() {
                Self::copy_to_clipboard(ctx, &raw);
                self.copied_at = Some(Instant::now());
            }
            ctx.request_repaint();
        }
    }

    pub(crate) fn submit_explain_followup(&mut self, ctx: &egui::Context) {
        let question = self.followup_input.trim().to_string();
        if question.is_empty() {
            return;
        }
        let Some((crop, _)) = self.last_crop.clone() else {
            return;
        };
        let previous = match &self.content {
            PopupContent::Result { output, .. } => output.primary_text.clone(),
            _ => String::new(),
        };
        self.followup_input.clear();

        if !self.config.has_byok_key() {
            self.show_toast(
                ctx,
                "BYOK API Key Required",
                "Configure a Gemini or OpenAI-compatible API key in config.json to ask follow-up questions.",
                true,
                Some(crop.screen_rect),
            );
            return;
        }

        self.request_id = self.request_id.wrapping_add(1);
        let req_id = self.request_id;
        self.active_action = SnipAction::ExplainCode;
        self.content = PopupContent::Loading {
            action: SnipAction::ExplainCode,
        };

        let target_lang = self.config.normalized_target_language();
        let prompt = format!(
            "You are a sharp senior software engineer answering a follow-up question in `{target_lang}` using concise GitHub-flavored Markdown about this code screenshot.\n\n\
             Previous explanation:\n{previous}\n\n\
             Follow-up question: {question}\n\n\
             Answer directly and concisely with inline `code` and short bullets or code snippets as needed."
        );
        let provider = crate::providers::byok_ai::ByokAiProvider::new(
            self.http.clone(),
            self.config.ai_provider.clone(),
        );
        let provider_label = provider.label();
        let ui_tx = self.ui_tx.clone();
        let egui_slot = Arc::clone(&self.egui_slot);

        self.tokio_handle.spawn(async move {
            let jpeg = match crop.encode_vision_jpeg() {
                Ok(b) => b,
                Err(err) => {
                    let _ = ui_tx.send(UiEvent::ProcessingFinished {
                        request_id: req_id,
                        action: SnipAction::ExplainCode,
                        result: Err(crate::providers::SnipError::ProviderFailed(err.to_string())),
                    });
                    crate::ui::wake_ui(&egui_slot);
                    return;
                }
            };
            let mut input = crate::providers::SnipInput::from_jpeg(
                jpeg,
                None,
                SnipAction::ExplainCode,
                target_lang,
            );
            input.custom_prompt = Some(prompt);

            let delta_tx = ui_tx.clone();
            let delta_slot = Arc::clone(&egui_slot);
            let delta_label = provider_label.clone();
            let on_delta: crate::providers::DeltaCallback = Arc::new(move |chunk: &str| {
                let _ = delta_tx.send(UiEvent::ProcessingDelta {
                    request_id: req_id,
                    action: SnipAction::ExplainCode,
                    provider_label: delta_label.clone(),
                    text: chunk.to_string(),
                });
                crate::ui::wake_ui(&delta_slot);
            });

            use crate::providers::SnipProvider;
            let result = provider.process_streaming(input, on_delta).await;
            let _ = ui_tx.send(UiEvent::ProcessingFinished {
                request_id: req_id,
                action: SnipAction::ExplainCode,
                result,
            });
            crate::ui::wake_ui(&egui_slot);
        });
        ctx.request_repaint();
    }

    pub(crate) fn copy_to_clipboard(ctx: &egui::Context, text: &str) {
        if clipboard::copy_text(text).is_ok() {
            return;
        }
        ctx.copy_text(text.to_string());
    }
}

impl eframe::App for SnipPopupApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::CLEAR_COLOR_RGBA
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_events(ctx);
        self.poll_pending_capture(ctx);
        let pin_events = self.pins.drain_pending_events(ctx);
        for ev in pin_events {
            self.execute_cropped_command(ctx, ev.cropped, ev.command, 0);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.process_events(&ctx);
        self.poll_pending_capture(&ctx);
        self.render_overlay_viewport(&ctx);

        let pin_events = self.pins.render_all(&ctx);
        for ev in pin_events {
            self.execute_cropped_command(&ctx, ev.cropped, ev.command, 0);
        }

        if !self.visible {
            return;
        }
        self.apply_dwm_styling_once();

        let editing_text = ctx.egui_wants_keyboard_input();
        if !editing_text && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.hide_popup(&ctx);
            return;
        }

        if !editing_text
            && ctx.input(|i| i.modifiers.matches_logically(Modifiers::CTRL) && i.key_pressed(Key::C))
        {
            self.copy_primary_result(&ctx);
        }

        if matches!(
            self.content,
            PopupContent::Loading { .. }
                | PopupContent::Ocr {
                    ai_enhancing: true,
                    ..
                }
        ) {
            ctx.request_repaint_after(Duration::from_millis(24));
        }

        if let PopupContent::Toast {
            remaining,
            last_tick,
            ..
        } = &mut self.content
        {
            let now = Instant::now();
            let hovered = ctx.input(|i| i.pointer.has_pointer());
            let dt = now.saturating_duration_since(*last_tick);
            *last_tick = now;
            if !self.pinned && !hovered {
                *remaining = remaining.saturating_sub(dt);
                if remaining.is_zero() {
                    self.hide_popup(&ctx);
                    return;
                }
                ctx.request_repaint_after(Duration::from_millis(16));
            } else {
                ctx.request_repaint_after(Duration::from_millis(80));
            }
        }

        if self
            .copied_at
            .map(|t| t.elapsed() < COPY_FEEDBACK_DURATION)
            .unwrap_or(false)
            || self
                .ocr_copied_at
                .map(|t| t.elapsed() < COPY_FEEDBACK_DURATION)
                .unwrap_or(false)
        {
            ctx.request_repaint_after(Duration::from_millis(160));
        }

        let is_toast = matches!(self.content, PopupContent::Toast { .. });
        let is_focused = ctx.input(|i| i.viewport().focused).unwrap_or(false);
        if is_focused {
            self.was_focused = true;
        } else if !is_toast
            && !self.pinned
            && self.was_focused
            && self.opened_at.elapsed() > FOCUS_GRACE_PERIOD
        {
            self.hide_popup(&ctx);
            return;
        }

        popup_view::render_popup(self, ui, &ctx);

        if self.popup_cloaked {
            self.popup_cloak_frames = self.popup_cloak_frames.saturating_add(1);
            let canvas_h = ui.max_rect().height();
            let size_synced = (canvas_h - self.current_height).abs() <= 4.0;
            if (size_synced && self.popup_cloak_frames >= 3) || self.popup_cloak_frames >= 8 {
                let _ = window::apply_popup_dwm_styling();
                window::set_popup_cloaked(false);
                self.popup_cloaked = false;
            } else {
                ctx.request_repaint();
            }
        }
    }
}

/// Creates a crisp center-cropped 80×80 (2× HiDPI for 40×40 logical) thumbnail texture for the Copy toast.
fn build_toast_thumbnail(ctx: &egui::Context, cropped: &CroppedImage) -> egui::TextureHandle {
    let target = 80u32;
    let rgba = if let Some(img) =
        image::RgbaImage::from_raw(cropped.width, cropped.height, cropped.rgba.clone())
    {
        let side = cropped.width.min(cropped.height).max(1);
        let x0 = (cropped.width - side) / 2;
        let y0 = (cropped.height - side) / 2;
        let sub = image::imageops::crop_imm(&img, x0, y0, side, side).to_image();
        let resized =
            image::imageops::resize(&sub, target, target, image::imageops::FilterType::Triangle);
        resized.into_raw()
    } else {
        vec![24u8; (target * target * 4) as usize]
    };
    let color_image =
        egui::ColorImage::from_rgba_unmultiplied([target as usize, target as usize], &rgba);
    ctx.load_texture(
        "toast-copy-thumb",
        color_image,
        egui::TextureOptions::LINEAR,
    )
}
