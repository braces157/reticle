use crate::capture::{capture_virtual_screen, CroppedImage, ScreenRect};
use crate::clipboard;
use crate::config::{self, AppConfig, ProviderMode};
use crate::ocr_format::{self, SmartFormatKind};
use crate::pin::PinManager;
use crate::prefetch::{ActionAttach, OcrAttach, PrefetchManager};
use crate::providers::byok_ai::{default_ask_system_prompt, strip_outer_code_fence, ByokAiProvider};
use crate::providers::{
    build_http_client, try_build_http_client, AskAttachment, AskRequest, AskRole, AskTurn,
    SnipAction, SnipError, SnipOutput,
};
use crate::record::{
    recover_orphaned_recordings, resolve_recordings_dir, RecordArtifact, RecordControl,
    RecordController, RecordHudViewport, RecordRequest,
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
use std::time::{Duration, Instant, SystemTime};

pub(crate) const POPUP_WIDTH: f32 = 400.0;
pub(crate) const QUICK_ASK_POPUP_WIDTH: f32 = 460.0;
pub(crate) const POPUP_HEIGHT_MAX_RESULT: f32 = 520.0;
pub(crate) const QUICK_ASK_HEIGHT_MAX: f32 = 560.0;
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
    RecordingDone {
        artifact: RecordArtifact,
        thumb: Option<egui::TextureHandle>,
    },
    Notice {
        title: String,
        message: String,
        is_warning: bool,
    },
}

pub(crate) struct QuickAskPreview {
    pub texture: egui::TextureHandle,
    pub dims: (u32, u32),
}

pub(crate) struct QuickAskState {
    pub(crate) turns: Vec<AskTurn>,
    pub(crate) draft: String,
    pub(crate) pending_attachment: Option<AskAttachment>,
    pub(crate) pending_preview: Option<QuickAskPreview>,
    pub(crate) streaming_text: Option<String>,
    pub(crate) provider_label: Option<String>,
    pub(crate) is_streaming: bool,
    pub(crate) error: Option<String>,
    pub(crate) needs_input_focus: bool,
    pub(crate) summoned_at: Option<Instant>,
    pub(crate) focus_logged: bool,
    pub(crate) needs_scroll_to_bottom: bool,
}

impl QuickAskState {
    pub(crate) fn new(
        initial_attachment: Option<AskAttachment>,
        summoned_at: Option<Instant>,
    ) -> Self {
        Self {
            turns: Vec::new(),
            draft: String::new(),
            pending_attachment: initial_attachment,
            pending_preview: None,
            streaming_text: None,
            provider_label: None,
            is_streaming: false,
            error: None,
            needs_input_focus: true,
            summoned_at,
            focus_logged: false,
            needs_scroll_to_bottom: false,
        }
    }

    pub(crate) fn latest_assistant_text(&self) -> Option<&str> {
        if let Some(ref stream) = self.streaming_text
            && !stream.trim().is_empty()
        {
            return Some(stream.as_str());
        }
        self.turns
            .iter()
            .rev()
            .find(|t| t.role == AskRole::Assistant && !t.text.trim().is_empty())
            .map(|t| t.text.as_str())
    }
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
    QuickAsk(QuickAskState),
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
    config_mtime: Option<SystemTime>,
    ui_tx: Sender<UiEvent>,
    ui_rx: Receiver<UiEvent>,
    egui_slot: EguiContextSlot,
    http: crate::http::HttpClient,
    ssh_tunnel: SshTunnelManager,
    tray_controller: TrayController,

    snip_overlay: Option<SnipOverlaySession>,
    pins: PinManager,
    prefetch: PrefetchManager,
    recorder: RecordController,
    record_hud: RecordHudViewport,
    record_settings_dirty: bool,
    quit_pending: bool,
    overlay_vp_registered: bool,
    pending_capture: Option<(SnipMode, Instant)>,
    visible: bool,
    needs_initial_hide: bool,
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
    active_ask_abort: Option<crate::http::CancelToken>,
    prev_foreground_hwnd: Option<isize>,
    pending_quick_ask_focus: bool,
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
        tray_controller: TrayController,
    ) -> Self {
        // Run orphaned recording recovery ONLY in production startup (never in unit tests).
        let recovered = recover_orphaned_recordings(config.record.save_dir.as_deref());
        if !recovered.is_empty() {
            log::info!("Recovered {} orphaned recording(s) at startup", recovered.len());
            let _ = ui_tx.send(UiEvent::ShowToast {
                title: "Recovered Recording".to_string(),
                message: format!(
                    "Recovered {} interrupted recording(s) in your Recordings folder.",
                    recovered.len()
                ),
                is_warning: false,
            });
        }
        Self::with_context(
            &cc.egui_ctx,
            config,
            config_path,
            ui_tx,
            ui_rx,
            egui_slot,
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
        tray_controller: TrayController,
    ) -> Self {
        Self::with_context(
            ctx,
            config,
            config_path,
            ui_tx,
            ui_rx,
            egui_slot,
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
        tray_controller: TrayController,
    ) -> Self {
        theme::apply_theme(ctx);
        let _ = egui_slot.set(ctx.clone());
        window::set_popup_cloaked(true);
        let _ = window::apply_popup_dwm_styling();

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

        let config_mtime = std::fs::metadata(&config_path).ok().and_then(|m| m.modified().ok());
        let recorder = RecordController::new();
        let record_hud = RecordHudViewport::new(recorder.snapshot());

        Self {
            config,
            config_path,
            config_mtime,
            ui_tx,
            ui_rx,
            egui_slot,
            http,
            ssh_tunnel,
            tray_controller,
            snip_overlay: None,
            pins: PinManager::default(),
            prefetch: PrefetchManager::new(),
            recorder,
            record_hud,
            record_settings_dirty: false,
            quit_pending: false,
            overlay_vp_registered: false,
            pending_capture: None,
            visible: false,
            needs_initial_hide: true,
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
            active_ask_abort: None,
            prev_foreground_hwnd: None,
            pending_quick_ask_focus: false,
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

    pub(crate) fn abort_active_ask(&mut self) {
        if let Some(handle) = self.active_ask_abort.take() {
            handle.abort();
        }
        self.request_id = self.request_id.wrapping_add(1);
        if let PopupContent::QuickAsk(state) = &mut self.content {
            state.is_streaming = false;
            if let Some(partial) = state.streaming_text.take()
                && !partial.trim().is_empty()
            {
                state.turns.push(AskTurn {
                    role: AskRole::Assistant,
                    text: partial.trim().to_string(),
                    attachment: None,
                });
            }
        }
    }

    pub(crate) fn handle_quick_ask_escape(&mut self, ctx: &egui::Context) {
        let is_streaming = matches!(
            &self.content,
            PopupContent::QuickAsk(state) if state.is_streaming
        );
        if is_streaming {
            self.abort_active_ask();
            if let PopupContent::QuickAsk(state) = &mut self.content {
                state.needs_input_focus = true;
            }
            ctx.request_repaint();
        } else {
            self.hide_popup(ctx);
        }
    }

    pub(crate) fn hide_popup(&mut self, ctx: &egui::Context) {
        self.abort_active_ask();
        self.visible = false;
        self.was_focused = false;
        self.popup_cloaked = false;
        self.popup_cloak_frames = 0;
        self.pending_quick_ask_focus = false;
        self.content = PopupContent::Hidden;
        self.prefetch.cancel_all();
        window::set_popup_cloaked(true);
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        window::restore_foreground_window(self.prev_foreground_hwnd.take());
    }

    fn show_popup_at(&mut self, ctx: &egui::Context, pos_logical: Pos2, size_logical: Vec2) {
        let was_visible = self.visible;
        let is_toast = matches!(self.content, PopupContent::Toast { .. });
        self.visible = true;
        self.needs_initial_hide = false;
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

    pub(crate) fn active_popup_width(&self) -> f32 {
        if matches!(self.content, PopupContent::QuickAsk(_)) {
            QUICK_ASK_POPUP_WIDTH
        } else {
            POPUP_WIDTH
        }
    }

    pub(crate) fn active_popup_max_height(&self) -> f32 {
        if matches!(self.content, PopupContent::QuickAsk(_)) {
            QUICK_ASK_HEIGHT_MAX
        } else {
            POPUP_HEIGHT_MAX_RESULT
        }
    }

    pub(crate) fn sync_measured_height(&mut self, ctx: &egui::Context, measured_total_h: f32) {
        let width = self.active_popup_width();
        let target = measured_total_h.clamp(84.0, self.active_popup_max_height());
        if (target - self.current_height).abs() > 3.0 {
            self.current_height = target;
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(width, target)));
            ctx.request_repaint();
        }
    }

    fn show_or_resize_popup(
        &mut self,
        ctx: &egui::Context,
        anchor: Option<ScreenRect>,
        height: f32,
        reposition: bool,
    ) {
        let width = self.active_popup_width();
        if reposition || !self.visible {
            let pos = window::compute_popup_pos_with_width(ctx, anchor, width, height);
            self.show_popup_at(ctx, pos, Vec2::new(width, height));
        } else {
            self.current_height = height;
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(width, height)));
            ctx.request_repaint();
        }
    }

    pub(crate) fn trigger_snip_overlay(&mut self, ctx: &egui::Context) {
        self.request_snip(ctx, SnipMode::Interactive);
    }

    pub(crate) fn open_config(&self) {
        window::open_path_in_shell(&self.config_path);
    }

    fn request_snip(&mut self, ctx: &egui::Context, mode: SnipMode) {
        if self.quit_pending || self.recorder.is_active() {
            log::info!("Recording or shutdown active; ignoring snip overlay request ({mode:?})");
            return;
        }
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

    fn reload_config_if_modified(&mut self) {
        let mtime = std::fs::metadata(&self.config_path)
            .ok()
            .and_then(|m| m.modified().ok());
        if mtime != self.config_mtime {
            self.config_mtime = mtime;
            if let Ok(latest) = config::load_or_create_at(&self.config_path) {
                let proxy_changed = latest.effective_proxy() != self.config.effective_proxy();
                if latest.ssh_tunnel != self.config.ssh_tunnel
                    && let Err(err) = self.ssh_tunnel.sync(latest.ssh_tunnel.as_ref())
                {
                    log::warn!("SSH tunnel sync failed on auto-reload: {err}");
                }
                if proxy_changed {
                    self.http = build_http_client(latest.effective_proxy().as_deref());
                }
                self.config = latest;
                self.prefetch.cancel_all();
            }
        }
    }

    fn start_snip_overlay_now(&mut self, ctx: &egui::Context, mode: SnipMode) {
        self.prefetch.cancel_all();
        self.reload_config_if_modified();
        match capture_virtual_screen() {
            Ok(capture) => {
                let b = capture.bounds();
                // Cloak + pre-size overlay HWND in exact physical pixels before showing so Windows
                // never flashes white and mixed-DPI winit logical commands never shift Monitor 2
                // onto Monitor 1.
                prepare_overlay_window_cloaked(b);
                let session = SnipOverlaySession::new(ctx, capture, mode, self.config.record.clone());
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
        self.abort_active_ask();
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
        self.abort_active_ask();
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
        self.abort_active_ask();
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

    pub(crate) fn save_copied_toast_image(&mut self, _ctx: &egui::Context) {
        let cropped = match &self.content {
            PopupContent::Toast {
                kind: ToastKind::CopiedImage { cropped, .. },
                ..
            } => Some(cropped.clone()),
            _ => None,
        };
        if let Some(img) = cropped {
            let save_dir = self.config.save_dir.clone();
            let tx = self.ui_tx.clone();
            let slot = Arc::clone(&self.egui_slot);
            std::thread::spawn(move || {
                let (title, message, is_warning) =
                    match crate::capture::encode_rgba_to_png(img.width, img.height, &img.rgba)
                        .map_err(|e| e.to_string())
                        .and_then(|png| {
                            save::save_png_bytes(save_dir.as_deref(), &png)
                                .map_err(|e| e.to_string())
                        }) {
                        Ok(path) => {
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.display().to_string());
                            ("Screenshot saved", name, false)
                        }
                        Err(err) => ("Save failed", err, true),
                    };
                let _ = tx.send(UiEvent::ShowToast {
                    title: title.to_string(),
                    message,
                    is_warning,
                });
                crate::ui::wake_ui(&slot);
            });
        }
    }

    fn show_recording_done_toast(&mut self, ctx: &egui::Context, artifact: RecordArtifact) {
        self.abort_active_ask();
        let total = Duration::from_secs(8);
        let h = if artifact.warning.is_some() { 76.0 } else { TOAST_HEIGHT };
        let thumb = artifact.poster.as_ref().map(|p| {
            ctx.load_texture(
                "toast-record-thumb",
                egui::ColorImage::from_rgba_unmultiplied(
                    [p.width as usize, p.height as usize],
                    &p.rgba,
                ),
                egui::TextureOptions::LINEAR,
            )
        });
        self.content = PopupContent::Toast {
            kind: ToastKind::RecordingDone { artifact, thumb },
            total,
            remaining: total,
            last_tick: Instant::now(),
        };
        let pos = window::compute_toast_pos(ctx, None, TOAST_WIDTH, h);
        self.show_popup_at(ctx, pos, Vec2::new(TOAST_WIDTH, h));
    }

    pub(crate) fn copy_recording_toast_file(&mut self, ctx: &egui::Context) {
        let path = match &self.content {
            PopupContent::Toast {
                kind: ToastKind::RecordingDone { artifact, .. },
                ..
            } => Some(artifact.path.clone()),
            _ => None,
        };
        if let Some(path) = path {
            match clipboard::copy_file_path(&path) {
                Ok(()) => {
                    if let PopupContent::Toast {
                        kind: ToastKind::RecordingDone { artifact, .. },
                        remaining,
                        total,
                        ..
                    } = &mut self.content
                    {
                        artifact.copied_to_clipboard = true;
                        *remaining = *total;
                    }
                    self.copied_at = Some(Instant::now());
                    ctx.request_repaint();
                }
                Err(err) => {
                    self.show_toast(ctx, "Clipboard Busy", err.to_string(), true, None);
                }
            }
        }
    }

    pub(crate) fn open_recording_toast_file(&mut self, ctx: &egui::Context) {
        let path = match &self.content {
            PopupContent::Toast {
                kind: ToastKind::RecordingDone { artifact, .. },
                ..
            } => Some(artifact.path.clone()),
            _ => None,
        };
        if let Some(path) = path {
            window::open_path_in_shell(&path);
            self.hide_popup(ctx);
        }
    }

    pub(crate) fn reveal_recording_toast_file(&mut self, ctx: &egui::Context) {
        let path = match &self.content {
            PopupContent::Toast {
                kind: ToastKind::RecordingDone { artifact, .. },
                ..
            } => Some(artifact.path.clone()),
            _ => None,
        };
        if let Some(path) = path {
            window::reveal_in_explorer(&path);
            self.hide_popup(ctx);
        }
    }

    fn persist_record_settings(&mut self, updated: crate::record::RecordSettings) {
        if self.config.record == updated && !self.record_settings_dirty {
            return;
        }
        self.config.record = updated.clone();
        self.record_settings_dirty = true;
        match config::update_config_file(&self.config_path, &self.config, |cfg| {
            cfg.record = updated;
        }) {
            Ok(merged) => {
                self.config = merged;
                self.record_settings_dirty = false;
                self.config_mtime = std::fs::metadata(&self.config_path)
                    .ok()
                    .and_then(|m| m.modified().ok());
            }
            Err(err) => {
                log::warn!("Failed to persist updated record settings (will retry): {err}");
            }
        }
    }

    fn complete_shutdown(&mut self, ctx: &egui::Context) {
        self.quit_pending = false;
        self.record_hud.hide(ctx);
        self.ssh_tunnel.stop();
        self.pins.close_all(ctx);
        self.tray_controller.request_shutdown();
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn request_quit(&mut self, ctx: &egui::Context) {
        if self.recorder.is_active() {
            if !self.quit_pending {
                log::info!("Quit requested while recording; stopping and waiting for MP4 finalization");
                self.quit_pending = true;
                self.snip_overlay = None;
                hide_overlay_viewport(ctx);
                self.recorder.send_control(RecordControl::Stop);
            }
            ctx.request_repaint_after(Duration::from_millis(50));
        } else {
            // Drain any queued terminal RecordingFinished(Err) before shutting down so a
            // failure/recovery-path toast is never silently lost on Quit.
            self.quit_pending = true;
            self.process_events(ctx);
            if self.quit_pending && !self.recorder.is_active() {
                self.complete_shutdown(ctx);
            }
        }
    }

    fn start_recording(&mut self, ctx: &egui::Context, request: RecordRequest) {
        self.persist_record_settings(request.settings.clone());
        let target_bounds = request.target.bounds_phys();
        let monitor_bounds = request.target.monitor_rect_phys();
        let hud_ready = self.record_hud.show(ctx, target_bounds, monitor_bounds);
        match self.recorder.start(
            request,
            Some(hud_ready),
            self.ui_tx.clone(),
            Arc::clone(&self.egui_slot),
        ) {
            Ok(()) => {
                self.tray_controller.set_recording(true);
            }
            Err(err) => {
                log::error!("Failed to start recording: {err}");
                self.tray_controller.set_recording(false);
                self.record_hud.hide(ctx);
                self.show_toast(ctx, "Recording Unavailable", err, true, None);
            }
        }
    }

    fn handle_toggle_record(&mut self, ctx: &egui::Context) {
        if self.quit_pending {
            return;
        }
        if self.recorder.is_active() {
            self.recorder.send_control(RecordControl::Stop);
            ctx.request_repaint();
            return;
        }
        if self.snip_overlay.is_some() {
            // Dismiss open overlay cleanly if toggle hotkey is pressed while armed.
            self.snip_overlay = None;
            hide_overlay_viewport(ctx);
            self.prefetch.cancel_all();
            return;
        }
        self.request_snip(ctx, SnipMode::Record);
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
            SnipOverlayResult::RecordRequested(request) => {
                self.prefetch.cancel_all();
                self.start_recording(ctx, request);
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

        // If AI OCR was already launched immediately on click, merge late local Windows OCR
        // only as an instant preview while AI hasn't emitted its first token yet.
        if use_ai_ocr && matches!(self.content, PopupContent::Ocr { .. }) {
            let mut preview_copy: Option<String> = None;
            let mut preview_height: Option<f32> = None;
            if let PopupContent::Ocr {
                text,
                raw_text,
                format_kind,
                format_badge,
                ai_enhancing,
                user_edited,
                is_formatted_view,
            } = &mut self.content
                && let Ok(local) = result
            {
                let trimmed = local.trim();
                if !trimmed.is_empty() && raw_text.is_empty() {
                    *raw_text = trimmed.to_string();
                }
                if !trimmed.is_empty() && *ai_enhancing && !*user_edited && text.is_empty() {
                    let detected_kind = Some(ocr_format::detect_kind(trimmed));
                    let formatted = if matches!(
                        detected_kind,
                        Some(SmartFormatKind::Json | SmartFormatKind::Code)
                    ) {
                        Some(ocr_format::smart_format(trimmed))
                    } else {
                        None
                    };
                    let (display_text, badge, is_fmt) = match formatted {
                        Some(res) => (res.text, Some(res.kind.label()), true),
                        None => (trimmed.to_string(), None, false),
                    };
                    preview_height = Some(window::estimate_ocr_height(&display_text));
                    preview_copy = Some(display_text.clone());
                    *text = display_text;
                    *format_kind = detected_kind;
                    *format_badge = badge;
                    *is_formatted_view = is_fmt;
                }
            }
            if let Some(payload) = preview_copy {
                Self::copy_to_clipboard(ctx, &payload);
                self.copied_at = Some(Instant::now());
            }
            if let Some(h) = preview_height {
                self.sync_measured_height(ctx, h);
                ctx.request_repaint();
            }
            return;
        }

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
                        self.copied_at = Some(Instant::now());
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
                    self.show_or_resize_popup(ctx, anchor, height, true);
                    if use_ai_ocr {
                        self.start_ai_ocr_stream(ctx);
                    }
                }
            }
            Err(err) => {
                if use_ai_ocr && self.last_crop.is_some() {
                    self.open_ai_ocr_card_immediately(ctx, anchor);
                } else {
                    self.show_toast(ctx, "OCR Failed", err, true, anchor);
                }
            }
        }
    }

    /// Opens the OCR card immediately in BYOK mode and fires the AI OCR request without
    /// waiting 1-3s for local multi-pass Windows OCR to finish first.
    fn open_ai_ocr_card_immediately(&mut self, ctx: &egui::Context, anchor: Option<ScreenRect>) {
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
        self.show_or_resize_popup(ctx, anchor, height, true);
        self.start_ai_ocr_stream(ctx);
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
            let use_ai_ocr = self.config.mode == ProviderMode::Byok && self.config.has_byok_key();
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
                    if use_ai_ocr {
                        self.open_ai_ocr_card_immediately(ctx, Some(screen_rect));
                    }
                    return;
                }
                OcrAttach::Miss => {
                    if use_ai_ocr {
                        // Start AI OCR immediately (also starts a single background local OCR task
                        // inside PrefetchManager); attach as a waiter so we never double-run OCR.
                        self.open_ai_ocr_card_immediately(ctx, Some(screen_rect));
                        let _ = self.prefetch.attach_or_take_ocr(
                            screen_rect,
                            doc_revision,
                            self.ocr_copy_request_id,
                            self.ui_tx.clone(),
                            Arc::clone(&self.egui_slot),
                        );
                        return;
                    }
                }
            }
        } else if !matches!(command, SnipCommand::Translate | SnipCommand::ExplainCode) {
            self.prefetch.cancel_all();
        }

        match execute_snip_command(
            cropped,
            command,
            &self.config,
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
            ActionOutcome::OpenQuickAsk(crop) => {
                self.open_quick_ask_with_crop(ctx, crop, doc_revision);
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
            if let Some(updated_rec) = self
                .snip_overlay
                .as_mut()
                .and_then(|s| s.take_updated_record_settings())
            {
                self.persist_record_settings(updated_rec);
            }
            if let Some(result) = outcome {
                self.snip_overlay = None;
                hide_overlay_viewport(ctx);
                self.handle_overlay_result(ctx, result);
            } else if let Some(ref overlay) = self.snip_overlay {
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
        let next_lang = new_lang.to_string();
        self.config.target_language = next_lang.clone();
        match config::update_config_file(&self.config_path, &self.config, |cfg| {
            cfg.target_language = next_lang;
        }) {
            Ok(merged) => {
                self.config = merged;
                self.config_mtime = std::fs::metadata(&self.config_path)
                    .ok()
                    .and_then(|m| m.modified().ok());
            }
            Err(err) => {
                log::warn!("Failed to persist updated target_language: {err}");
            }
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

        self.abort_active_ask();
        let req_id = self.request_id;
        self.active_action = action;

        let anchor = Some(crop.screen_rect);

        match self.prefetch.dispatch_or_attach_action(
            crop,
            doc_revision,
            action,
            &self.config,
            &self.http,
            req_id,
            self.ui_tx.clone(),
            Arc::clone(&self.egui_slot),
        ) {
            ActionAttach::Ready(output) => {
                self.ocr_expanded = output.primary_text.is_empty();
                let height = window::estimate_result_height(&output, self.ocr_expanded);
                self.content = PopupContent::Result {
                    output,
                    is_streaming: false,
                };
                self.show_or_resize_popup(ctx, anchor, height, reposition);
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
                self.show_or_resize_popup(ctx, anchor, height, reposition);
            }
            ActionAttach::AttachedStreaming { .. } | ActionAttach::Miss => {
                self.content = PopupContent::Loading { action };
                self.show_or_resize_popup(ctx, anchor, POPUP_HEIGHT_LOADING, reposition);
            }
        }
    }

    fn process_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.ui_rx.try_recv() {
            match event {
                UiEvent::TriggerSnip(mode) => self.request_snip(ctx, mode),
                UiEvent::ToggleRecord => self.handle_toggle_record(ctx),
                UiEvent::TriggerQuickAsk => self.open_quick_ask_standalone(ctx),
                UiEvent::RecordingFinished(result) => {
                    self.record_hud.hide(ctx);
                    self.tray_controller.set_recording(false);
                    self.recorder.poll_finished_worker();
                    match result {
                        Ok(artifact) => {
                            if self.quit_pending {
                                self.complete_shutdown(ctx);
                                return;
                            }
                            self.show_recording_done_toast(ctx, artifact);
                        }
                        Err(err) => {
                            // Never silently vanish if finalization failed during Quit — show error
                            // so the user sees any preserved `.part` path.
                            self.quit_pending = false;
                            self.show_toast(ctx, "Recording Failed", err, true, None);
                        }
                    }
                }
                UiEvent::RecordingDiscarded => {
                    self.record_hud.hide(ctx);
                    self.tray_controller.set_recording(false);
                    self.recorder.poll_finished_worker();
                    if self.quit_pending {
                        self.complete_shutdown(ctx);
                        return;
                    }
                    self.show_toast(
                        ctx,
                        "Recording Discarded",
                        "Recording cancelled and temporary file removed.",
                        false,
                        None,
                    );
                }
                UiEvent::AskDelta {
                    request_id,
                    provider_label,
                    text,
                } => {
                    if request_id != self.request_id {
                        continue;
                    }
                    if let PopupContent::QuickAsk(state) = &mut self.content {
                        state.provider_label = Some(provider_label);
                        state.streaming_text = Some(text);
                        state.is_streaming = true;
                        state.needs_scroll_to_bottom = true;
                    }
                    ctx.request_repaint();
                }
                UiEvent::AskFinished {
                    request_id,
                    provider_label,
                    result,
                } => {
                    if request_id != self.request_id {
                        continue;
                    }
                    self.active_ask_abort = None;
                    if let PopupContent::QuickAsk(state) = &mut self.content {
                        state.is_streaming = false;
                        state.provider_label = Some(provider_label);
                        state.streaming_text = None;
                        match result {
                            Ok(answer) => {
                                let trimmed = answer.trim();
                                if !trimmed.is_empty() {
                                    state.turns.push(AskTurn {
                                        role: AskRole::Assistant,
                                        text: trimmed.to_string(),
                                        attachment: None,
                                    });
                                }
                                state.error = None;
                                state.needs_scroll_to_bottom = true;
                            }
                            Err(err) => {
                                state.error = Some(err.to_string());
                            }
                        }
                        state.needs_input_focus = true;
                    }
                    ctx.request_repaint();
                }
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
                        self.show_or_resize_popup(ctx, anchor, est_h, true);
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
                            self.content = PopupContent::Result {
                                output,
                                is_streaming: false,
                            };
                            if self.visible {
                                self.sync_measured_height(ctx, height);
                                ctx.request_repaint();
                            } else {
                                self.show_or_resize_popup(ctx, anchor, height, true);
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
                            self.show_or_resize_popup(ctx, anchor, 176.0, true);
                        }
                        Err(err) => {
                            self.content = PopupContent::Error {
                                title: "Couldn't Process Snip".to_string(),
                                message: err.to_string(),
                            };
                            self.show_or_resize_popup(ctx, anchor, 176.0, true);
                        }
                    }
                }
                UiEvent::ConfigUpdated { config, toast } => {
                    // Prefer the latest valid on-disk config so a delayed tray ConfigUpdated
                    // snapshot can never revert newer UI-saved recording/language preferences.
                    let config = std::fs::read_to_string(&self.config_path)
                        .ok()
                        .and_then(|raw| AppConfig::from_json_str(&raw).ok())
                        .unwrap_or(*config);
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
                    self.config_mtime = std::fs::metadata(&self.config_path)
                        .ok()
                        .and_then(|m| m.modified().ok());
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
                UiEvent::OpenRecordingsFolder => {
                    match resolve_recordings_dir(self.config.record.save_dir.as_deref()) {
                        Ok(dir) => {
                            let _ = std::fs::create_dir_all(&dir);
                            window::open_path_in_shell(&dir);
                        }
                        Err(err) => {
                            self.show_toast(ctx, "Recordings Folder", err, true, None);
                        }
                    }
                }
                UiEvent::CloseAllPins => {
                    self.pins.close_all(ctx);
                }
                UiEvent::Quit => {
                    self.request_quit(ctx);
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
            PopupContent::QuickAsk(state) => state.latest_assistant_text().map(str::to_string),
            _ => None,
        };
        if let Some(text) = payload {
            Self::copy_to_clipboard(ctx, &text);
            self.copied_at = Some(Instant::now());
        }
    }

    fn finish_ocr_edit(&mut self, ctx: &egui::Context, updated: Option<String>) {
        if let Some(text) = updated {
            if !text.is_empty() {
                Self::copy_to_clipboard(ctx, &text);
                self.copied_at = Some(Instant::now());
            }
            ctx.request_repaint();
        }
    }

    pub(crate) fn apply_smart_format_ocr(&mut self, ctx: &egui::Context) {
        let updated = if let PopupContent::Ocr {
            text,
            raw_text,
            format_kind,
            format_badge,
            is_formatted_view,
            user_edited,
            ..
        } = &mut self.content
        {
            let source = if *user_edited { text.as_str() } else { raw_text.as_str() };
            let res = ocr_format::smart_format(source);
            *text = res.text;
            *format_kind = Some(res.kind);
            *format_badge = Some(res.kind.label());
            *is_formatted_view = true;
            Some(text.clone())
        } else {
            None
        };
        self.finish_ocr_edit(ctx, updated);
    }

    pub(crate) fn apply_join_ocr(&mut self, ctx: &egui::Context) {
        let updated = if let PopupContent::Ocr {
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
        self.finish_ocr_edit(ctx, updated);
    }

    pub(crate) fn reset_ocr_text(&mut self, ctx: &egui::Context) {
        let updated = if let PopupContent::Ocr {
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
        self.finish_ocr_edit(ctx, updated);
    }

    pub(crate) fn submit_explain_followup(&mut self, ctx: &egui::Context) {
        let question = self.followup_input.trim().to_string();
        if question.is_empty() {
            return;
        }
        let Some((crop, doc_revision)) = self.last_crop.clone() else {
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

        self.abort_active_ask();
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
        let cached_asset = self
            .prefetch
            .cached_vision_asset(crop.screen_rect, doc_revision);
        let ui_tx = self.ui_tx.clone();
        let egui_slot = Arc::clone(&self.egui_slot);

        let cancel = crate::http::CancelToken::new();
        let cancel_bg = cancel.clone();
        std::thread::spawn(move || {
            let (jpeg, pre_b64_dims) = if let Some(asset) = cached_asset {
                (asset.jpeg.as_ref().clone(), Some((asset.b64, asset.dims)))
            } else {
                match crop.encode_vision_jpeg_sized(
                    crate::capture::VISION_EDGE_DEFAULT,
                    crate::capture::VISION_QUALITY_DEFAULT,
                ) {
                    Ok((jpeg, w, h)) => {
                        let b64 = base64::Engine::encode(
                            &base64::engine::general_purpose::STANDARD,
                            &jpeg,
                        );
                        (jpeg, Some((Arc::new(b64), (w, h))))
                    }
                    Err(err) => {
                        let _ = ui_tx.send(UiEvent::ProcessingFinished {
                            request_id: req_id,
                            action: SnipAction::ExplainCode,
                            result: Err(crate::providers::SnipError::ProviderFailed(
                                err.to_string(),
                            )),
                        });
                        crate::ui::wake_ui(&egui_slot);
                        return;
                    }
                }
            };
            let mut input = crate::providers::SnipInput::from_jpeg(
                jpeg,
                None,
                SnipAction::ExplainCode,
                target_lang,
            );
            if let Some((b64, dims)) = pre_b64_dims {
                input = input.with_preencoded_b64(b64, dims);
            }
            input.custom_prompt = Some(prompt);

            let delta_tx = ui_tx.clone();
            let delta_slot = Arc::clone(&egui_slot);
            let delta_label = provider_label.clone();
            let acc_state = Arc::new(std::sync::Mutex::new((String::new(), None::<Instant>)));
            let on_delta: crate::providers::DeltaCallback = Arc::new(move |chunk: &str| {
                if chunk.is_empty() {
                    return;
                }
                let snapshot = if let Ok(mut guard) = acc_state.lock() {
                    guard.0.push_str(chunk);
                    let now = Instant::now();
                    let emit = match guard.1 {
                        None => {
                            guard.1 = Some(now);
                            true
                        }
                        Some(prev) if now.saturating_duration_since(prev) >= Duration::from_millis(30) => {
                            guard.1 = Some(now);
                            true
                        }
                        Some(_) => false,
                    };
                    emit.then(|| guard.0.clone())
                } else {
                    None
                };
                if let Some(full_so_far) = snapshot {
                    let _ = delta_tx.send(UiEvent::ProcessingDelta {
                        request_id: req_id,
                        action: SnipAction::ExplainCode,
                        provider_label: delta_label.clone(),
                        text: full_so_far,
                    });
                    crate::ui::wake_ui(&delta_slot);
                }
            });

            use crate::providers::SnipProvider;
            let result = provider.process_streaming(input, on_delta, Some(&cancel_bg));
            let _ = ui_tx.send(UiEvent::ProcessingFinished {
                request_id: req_id,
                action: SnipAction::ExplainCode,
                result,
            });
            crate::ui::wake_ui(&egui_slot);
        });
        self.active_ask_abort = Some(cancel);
        ctx.request_repaint();
    }

    pub(crate) fn copy_to_clipboard(ctx: &egui::Context, text: &str) {
        if clipboard::copy_text(text).is_ok() {
            return;
        }
        ctx.copy_text(text.to_string());
    }

    fn encode_crop_to_attachment(
        &self,
        crop: &CroppedImage,
        doc_revision: u64,
        label: String,
    ) -> Result<AskAttachment, String> {
        if let Some(asset) = self
            .prefetch
            .cached_vision_asset(crop.screen_rect, doc_revision)
        {
            return Ok(AskAttachment::Image {
                b64: asset.b64,
                mime: "image/jpeg",
                label,
            });
        }
        let (jpeg, _, _) = crop
            .encode_vision_jpeg_sized(
                crate::capture::VISION_EDGE_DEFAULT,
                crate::capture::VISION_QUALITY_DEFAULT,
            )
            .map_err(|e| e.to_string())?;
        let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &jpeg);
        Ok(AskAttachment::Image {
            b64: Arc::new(b64),
            mime: "image/jpeg",
            label,
        })
    }

    pub(crate) fn open_quick_ask_standalone(&mut self, ctx: &egui::Context) {
        let summoned_at = Instant::now();
        self.abort_active_ask();
        self.reload_config_if_modified();
        if self.prev_foreground_hwnd.is_none() {
            self.prev_foreground_hwnd = window::capture_foreground_window();
        }
        self.copied_at = None;
        self.content = PopupContent::QuickAsk(QuickAskState::new(None, Some(summoned_at)));
        let initial_h = 188.0;
        let pos = window::compute_quick_ask_center_pos(ctx, initial_h);
        self.show_popup_at(ctx, pos, Vec2::new(QUICK_ASK_POPUP_WIDTH, initial_h));
        self.pending_quick_ask_focus = true;
        let _ = window::focus_popup_window();
    }

    pub(crate) fn open_quick_ask_with_crop(
        &mut self,
        ctx: &egui::Context,
        crop: CroppedImage,
        doc_revision: u64,
    ) {
        let summoned_at = Instant::now();
        self.abort_active_ask();
        self.reload_config_if_modified();
        let anchor = Some(crop.screen_rect);
        let label = format!("Snip ({}×{})", crop.width, crop.height);
        let attachment = self.encode_crop_to_attachment(&crop, doc_revision, label);
        let preview = if attachment.is_ok() {
            Some(build_quick_ask_preview(ctx, crop.width, crop.height, &crop.rgba))
        } else {
            None
        };
        self.last_crop = Some((crop, doc_revision));
        self.copied_at = None;

        let mut state = match attachment {
            Ok(att) => {
                let mut s = QuickAskState::new(Some(att), Some(summoned_at));
                s.pending_preview = preview;
                s
            }
            Err(err) => {
                let mut s = QuickAskState::new(None, Some(summoned_at));
                s.error = Some(format!("Could not attach snip image: {err}"));
                s
            }
        };
        state.needs_input_focus = true;
        self.content = PopupContent::QuickAsk(state);
        self.show_or_resize_popup(ctx, anchor, 260.0, true);
        self.pending_quick_ask_focus = true;
        let _ = window::focus_popup_window();
    }

    pub(crate) fn attach_clipboard_to_quick_ask(&mut self, ctx: &egui::Context) {
        let result = clipboard::read_clipboard_content();
        let encoded = match result {
            Ok(Some(clipboard::ClipboardContent::Text(text))) => {
                let char_count = text.chars().count();
                let label = format!("Clipboard ({char_count} chars)");
                Ok(Some((
                    AskAttachment::Text {
                        content: text,
                        label,
                    },
                    None,
                )))
            }
            Ok(Some(clipboard::ClipboardContent::Image {
                width,
                height,
                rgba,
            })) => {
                let tmp = CroppedImage {
                    width,
                    height,
                    rgba,
                    screen_rect: ScreenRect {
                        x: 0,
                        y: 0,
                        width: width as i32,
                        height: height as i32,
                    },
                };
                match tmp.encode_vision_jpeg_sized(
                    crate::capture::VISION_EDGE_DEFAULT,
                    crate::capture::VISION_QUALITY_DEFAULT,
                ) {
                    Ok((jpeg, _, _)) => {
                        let preview = build_quick_ask_preview(ctx, tmp.width, tmp.height, &tmp.rgba);
                        let b64 = base64::Engine::encode(
                            &base64::engine::general_purpose::STANDARD,
                            &jpeg,
                        );
                        Ok(Some((
                            AskAttachment::Image {
                                b64: Arc::new(b64),
                                mime: "image/jpeg",
                                label: format!("Clipboard ({width}×{height})"),
                            },
                            Some(preview),
                        )))
                    }
                    Err(err) => Err(format!("Could not encode clipboard image: {err}")),
                }
            }
            Ok(None) => Ok(None),
            Err(err) => Err(format!("Could not read clipboard: {err}")),
        };

        if let PopupContent::QuickAsk(state) = &mut self.content {
            match encoded {
                Ok(Some((att, preview))) => {
                    state.pending_attachment = Some(att);
                    state.pending_preview = preview;
                    state.error = None;
                }
                Ok(None) => {
                    state.error = Some("Clipboard is empty (no text or image found).".to_string());
                }
                Err(err) => {
                    state.error = Some(err);
                }
            }
            state.needs_input_focus = true;
        }
        ctx.request_repaint();
    }

    pub(crate) fn attach_last_snip_to_quick_ask(&mut self, ctx: &egui::Context) {
        let crop_opt = self.last_crop.clone();
        let encoded = match crop_opt {
            Some((crop, doc_rev)) => {
                let label = format!("Snip ({}×{})", crop.width, crop.height);
                self.encode_crop_to_attachment(&crop, doc_rev, label).map(|att| {
                    let preview = build_quick_ask_preview(ctx, crop.width, crop.height, &crop.rgba);
                    Some((att, preview))
                })
            }
            None => Ok(None),
        };
        if let PopupContent::QuickAsk(state) = &mut self.content {
            match encoded {
                Ok(Some((att, preview))) => {
                    state.pending_attachment = Some(att);
                    state.pending_preview = Some(preview);
                    state.error = None;
                }
                Ok(None) => {
                    state.error = Some("No recent snip available yet.".to_string());
                }
                Err(err) => {
                    state.error = Some(format!("Could not attach last snip: {err}"));
                }
            }
            state.needs_input_focus = true;
        }
        ctx.request_repaint();
    }

    pub(crate) fn submit_quick_ask(&mut self, ctx: &egui::Context) {
        let question = match &self.content {
            PopupContent::QuickAsk(state) => state.draft.trim().to_string(),
            _ => return,
        };
        if question.is_empty() {
            return;
        }

        if !self.config.has_byok_key() {
            if let PopupContent::QuickAsk(state) = &mut self.content {
                state.error = Some(
                    "Quick AI Ask requires a Gemini or OpenAI-compatible API key in config.json."
                        .to_string(),
                );
                state.needs_input_focus = true;
            }
            ctx.request_repaint();
            return;
        }

        self.abort_active_ask();
        let req_id = self.request_id;

        let turns = if let PopupContent::QuickAsk(state) = &mut self.content {
            state.draft.clear();
            let attachment = state.pending_attachment.take();
            state.pending_preview = None;
            state.turns.push(AskTurn {
                role: AskRole::User,
                text: question,
                attachment,
            });
            state.is_streaming = true;
            state.streaming_text = Some(String::new());
            state.error = None;
            state.needs_scroll_to_bottom = true;
            state.needs_input_focus = true;
            state.turns.clone()
        } else {
            return;
        };

        let target_lang = self.config.normalized_target_language();
        let req = AskRequest {
            system_prompt: default_ask_system_prompt(&target_lang),
            turns,
            max_tokens: 1536,
            temperature: 0.3,
        };
        let provider = ByokAiProvider::new(self.http.clone(), self.config.ai_provider.clone());
        let provider_label = provider.label();
        let ui_tx = self.ui_tx.clone();
        let egui_slot = Arc::clone(&self.egui_slot);

        let cancel = crate::http::CancelToken::new();
        let cancel_bg = cancel.clone();
        std::thread::spawn(move || {
            let delta_tx = ui_tx.clone();
            let delta_slot = Arc::clone(&egui_slot);
            let delta_label = provider_label.clone();
            let acc_state = Arc::new(std::sync::Mutex::new((String::new(), None::<Instant>)));
            let on_delta: crate::providers::DeltaCallback = Arc::new(move |chunk: &str| {
                if chunk.is_empty() {
                    return;
                }
                let snapshot = if let Ok(mut guard) = acc_state.lock() {
                    guard.0.push_str(chunk);
                    let now = Instant::now();
                    let emit = match guard.1 {
                        None => {
                            guard.1 = Some(now);
                            true
                        }
                        Some(prev)
                            if now.saturating_duration_since(prev) >= Duration::from_millis(30) =>
                        {
                            guard.1 = Some(now);
                            true
                        }
                        Some(_) => false,
                    };
                    emit.then(|| guard.0.clone())
                } else {
                    None
                };
                if let Some(full_so_far) = snapshot {
                    let _ = delta_tx.send(UiEvent::AskDelta {
                        request_id: req_id,
                        provider_label: delta_label.clone(),
                        text: full_so_far,
                    });
                    crate::ui::wake_ui(&delta_slot);
                }
            });

            let result = provider
                .ask_streaming(req, on_delta, Some(&cancel_bg))
                .map(|(text, _)| text);
            let _ = ui_tx.send(UiEvent::AskFinished {
                request_id: req_id,
                provider_label,
                result,
            });
            crate::ui::wake_ui(&egui_slot);
        });

        self.active_ask_abort = Some(cancel);
        ctx.request_repaint();
    }
}

impl eframe::App for SnipPopupApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::CLEAR_COLOR_RGBA
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_events(ctx);
        self.poll_pending_capture(ctx);
        if self.recorder.poll_finished_worker() {
            // Re-drain events after reaping the worker so a just-queued RecordingFinished(Err)
            // clears `quit_pending` and stays visible before shutdown proceeds.
            self.process_events(ctx);
        }
        if ctx.input(|i| i.viewport().close_requested()) && self.recorder.is_active() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.request_quit(ctx);
        }
        if self.quit_pending {
            if self.recorder.is_active() {
                ctx.request_repaint_after(Duration::from_millis(50));
            } else {
                self.process_events(ctx);
                if self.quit_pending && !self.recorder.is_active() {
                    self.complete_shutdown(ctx);
                }
            }
        }
        let pin_events = self.pins.drain_pending_events(ctx);
        for ev in pin_events {
            self.execute_cropped_command(ctx, ev.cropped, ev.command, 0);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.ui_frame(ui);
    }
}

impl SnipPopupApp {
    pub(crate) fn ui_frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.process_events(&ctx);
        self.poll_pending_capture(&ctx);
        self.recorder.poll_finished_worker();
        self.render_overlay_viewport(&ctx);

        // Render capture-excluded recording HUD before `!self.visible` early return so the HUD
        // stays live and interactive while the root popup window remains hidden.
        if self.record_hud.is_active() {
            for ctrl in self.record_hud.render_and_drain(&ctx) {
                self.recorder.send_control(ctrl);
            }
        }

        let pin_events = self.pins.render_all(&ctx);
        for ev in pin_events {
            self.execute_cropped_command(&ctx, ev.cropped, ev.command, 0);
        }

        if !self.visible {
            if self.needs_initial_hide {
                self.needs_initial_hide = false;
                // eframe 0.37 calls window.set_visible(true) unconditionally after Frame 1
                // (ignoring ViewportBuilder::with_visible(false)); emitting Visible(false) here
                // runs right after post_rendering() in the same frame so autostart stays hidden.
                window::set_popup_cloaked(true);
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
            return;
        }
        self.apply_dwm_styling_once();

        let editing_text = ctx.egui_wants_keyboard_input();
        if !editing_text
            && !matches!(self.content, PopupContent::QuickAsk(_))
            && ctx.input(|i| i.key_pressed(Key::Escape))
        {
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
                | PopupContent::Result {
                    is_streaming: true,
                    ..
                }
                | PopupContent::Ocr {
                    ai_enhancing: true,
                    ..
                }
                | PopupContent::QuickAsk(QuickAskState {
                    is_streaming: true,
                    ..
                })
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

        match &self.content {
            PopupContent::Result { output, .. } => {
                theme::ensure_script_fonts_for_text(&ctx, &output.primary_text);
                if let Some(ref orig) = output.original_text {
                    theme::ensure_script_fonts_for_text(&ctx, orig);
                }
            }
            PopupContent::Ocr { text, .. } => {
                theme::ensure_script_fonts_for_text(&ctx, text);
            }
            PopupContent::QuickAsk(state) => {
                theme::ensure_script_fonts_for_text(&ctx, &state.draft);
                if let Some(ref s) = state.streaming_text {
                    theme::ensure_script_fonts_for_text(&ctx, s);
                }
                if let Some(last) = state.turns.last() {
                    theme::ensure_script_fonts_for_text(&ctx, &last.text);
                }
            }
            PopupContent::Error { title, message } => {
                theme::ensure_script_fonts_for_text(&ctx, title);
                theme::ensure_script_fonts_for_text(&ctx, message);
            }
            _ => {}
        }
        popup_view::render_popup(self, ui, &ctx);

        if self.popup_cloaked {
            self.popup_cloak_frames = self.popup_cloak_frames.saturating_add(1);
            if self.popup_cloak_frames == 1 {
                let _ = window::apply_popup_dwm_styling();
            }
            let canvas_h = ui.max_rect().height();
            let size_synced = (canvas_h - self.current_height).abs() <= 4.0;
            if (size_synced && self.popup_cloak_frames >= 3) || self.popup_cloak_frames >= 8 {
                let _ = window::apply_popup_dwm_styling();
                window::set_popup_cloaked(false);
                self.popup_cloaked = false;
                if self.pending_quick_ask_focus {
                    self.pending_quick_ask_focus = false;
                    let _ = window::focus_popup_window();
                }
            } else {
                ctx.request_repaint();
            }
        } else if self.pending_quick_ask_focus {
            self.pending_quick_ask_focus = false;
            let _ = window::focus_popup_window();
        }
    }
}

/// Creates a crisp center-cropped 80×80 (2× HiDPI for 40×40 logical) thumbnail directly from
/// `&cropped.rgba` via 2×2 supersampling — zero full-screenshot clone (~100x faster on 4K snips).
fn build_toast_thumbnail(ctx: &egui::Context, cropped: &CroppedImage) -> egui::TextureHandle {
    const TARGET: usize = 80;
    let w = cropped.width as usize;
    let h = cropped.height as usize;
    let pixels = if w > 0 && h > 0 && cropped.rgba.len() >= w * h * 4 {
        let side = w.min(h);
        let x0 = (w - side) / 2;
        let y0 = (h - side) / 2;
        let mut out = Vec::with_capacity(TARGET * TARGET);
        for dy in 0..TARGET {
            let sy0 = y0 + (dy * side) / TARGET;
            let sy1 = (y0 + ((dy * 2 + 1) * side) / (TARGET * 2)).min(h - 1);
            for dx in 0..TARGET {
                let sx0 = x0 + (dx * side) / TARGET;
                let sx1 = (x0 + ((dx * 2 + 1) * side) / (TARGET * 2)).min(w - 1);
                let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
                for (sy, sx) in [(sy0, sx0), (sy0, sx1), (sy1, sx0), (sy1, sx1)] {
                    let i = (sy * w + sx) * 4;
                    r += cropped.rgba[i] as u32;
                    g += cropped.rgba[i + 1] as u32;
                    b += cropped.rgba[i + 2] as u32;
                }
                out.push(egui::Color32::from_rgb((r >> 2) as u8, (g >> 2) as u8, (b >> 2) as u8));
            }
        }
        out
    } else {
        vec![egui::Color32::from_rgb(24, 24, 24); TARGET * TARGET]
    };
    ctx.load_texture(
        "toast-copy-thumb",
        egui::ColorImage::new([TARGET, TARGET], pixels),
        egui::TextureOptions::LINEAR,
    )
}

/// Downsamples an attached snip or clipboard image aspect-ratio-preservingly into at most
/// 360×128 (2× HiDPI for the 180×64 logical preview cap) via 2×2 box sampling and uploads once.
pub(crate) fn build_quick_ask_preview(
    ctx: &egui::Context,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> QuickAskPreview {
    const MAX_W: usize = 360;
    const MAX_H: usize = 128;

    let w = width as usize;
    let h = height as usize;
    let (dst_w, dst_h, pixels) = if w > 0 && h > 0 && rgba.len() >= w * h * 4 {
        let scale = (MAX_W as f32 / w as f32)
            .min(MAX_H as f32 / h as f32)
            .min(1.0);
        let dw = ((w as f32 * scale).round() as usize).clamp(1, MAX_W);
        let dh = ((h as f32 * scale).round() as usize).clamp(1, MAX_H);
        let mut out = Vec::with_capacity(dw * dh);
        for dy in 0..dh {
            let sy0 = (dy * h) / dh;
            let sy1 = (((dy * 2 + 1) * h) / (dh * 2)).min(h - 1);
            for dx in 0..dw {
                let sx0 = (dx * w) / dw;
                let sx1 = (((dx * 2 + 1) * w) / (dw * 2)).min(w - 1);
                let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
                for (sy, sx) in [(sy0, sx0), (sy0, sx1), (sy1, sx0), (sy1, sx1)] {
                    let i = (sy * w + sx) * 4;
                    r += rgba[i] as u32;
                    g += rgba[i + 1] as u32;
                    b += rgba[i + 2] as u32;
                }
                out.push(egui::Color32::from_rgb(
                    (r >> 2) as u8,
                    (g >> 2) as u8,
                    (b >> 2) as u8,
                ));
            }
        }
        (dw, dh, out)
    } else {
        (32, 24, vec![egui::Color32::from_rgb(24, 24, 28); 32 * 24])
    };

    let texture = ctx.load_texture(
        "quick-ask-preview",
        egui::ColorImage::new([dst_w, dst_h], pixels),
        egui::TextureOptions::LINEAR,
    );
    QuickAskPreview {
        texture,
        dims: (width, height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use std::sync::{mpsc, Arc, OnceLock};

    #[test]
    fn autostart_first_frame_hides_root_viewport_when_no_toast_queued() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel::<UiEvent>();
        let slot = Arc::new(OnceLock::new());
        let _ = slot.set(ctx.clone());
        let mut app = SnipPopupApp::new_for_test(
            &ctx,
            AppConfig::default(),
            std::env::temp_dir().join("reticle-autostart-test-config.json"),
            tx,
            rx,
            slot,
            TrayController::noop(),
        );

        let mut frame1 = ctx.run_ui(egui::RawInput::default(), |ui| app.ui_frame(ui));
        frame1.textures_delta.clear();
        let root_cmds = &frame1.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(
            root_cmds.contains(&ViewportCommand::Visible(false)),
            "expected Frame 1 in hidden autostart mode to emit ViewportCommand::Visible(false) to counter eframe::post_rendering(); got {root_cmds:?}"
        );

        // Subsequent hidden frames should not spam Visible(false).
        let mut frame2 = ctx.run_ui(egui::RawInput::default(), |ui| app.ui_frame(ui));
        frame2.textures_delta.clear();
        let root_cmds_2 = &frame2.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(
            !root_cmds_2.contains(&ViewportCommand::Visible(false)),
            "expected Frame 2 not to repeatedly emit ViewportCommand::Visible(false); got {root_cmds_2:?}"
        );
    }

    #[test]
    fn normal_startup_with_ready_toast_does_not_hide_root_viewport() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel::<UiEvent>();
        let _ = tx.send(UiEvent::ShowReadyToast {
            hotkey: "Alt+O".to_string(),
            override_print_screen: true,
        });
        let slot = Arc::new(OnceLock::new());
        let _ = slot.set(ctx.clone());
        let mut app = SnipPopupApp::new_for_test(
            &ctx,
            AppConfig::default(),
            std::env::temp_dir().join("reticle-ready-toast-test-config.json"),
            tx,
            rx,
            slot,
            TrayController::noop(),
        );

        let mut frame1 = ctx.run_ui(egui::RawInput::default(), |ui| app.ui_frame(ui));
        frame1.textures_delta.clear();
        let root_cmds = &frame1.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(
            root_cmds.contains(&ViewportCommand::Visible(true)),
            "expected ready toast startup to emit Visible(true); got {root_cmds:?}"
        );
        assert!(
            !root_cmds.contains(&ViewportCommand::Visible(false)),
            "expected ready toast startup not to emit Visible(false); got {root_cmds:?}"
        );
    }
}
