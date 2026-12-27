mod ocr;
mod quick_ask;
mod record;
mod scroll;
mod settings;
mod thumbnails;

use crate::capture::{CroppedImage, ScreenRect, capture_virtual_screen};
use crate::clipboard;
use crate::config::{self, AppConfig};
use crate::ocr_format::SmartFormatKind;
use crate::pin::PinManager;
use crate::prefetch::{ActionAttach, ActionSubscriber, PrefetchManager};
use crate::providers::{
    SnipAction, SnipError, SnipOutput, build_http_client, try_build_http_client,
};
use crate::record::{
    RecordArtifact, RecordController, RecordHudViewport, collect_orphaned_partial_candidates,
    recover_orphaned_candidates,
};
use crate::scroll::{ScrollController, ScrollHud};
use crate::snip::save;
use crate::snip::{
    ActionOutcome, SnipCommand, SnipMode, SnipOverlayResult, SnipOverlaySession,
    execute_snip_command, hide_overlay_viewport, overlay_viewport_id,
    prepare_overlay_window_cloaked,
};
use crate::ssh_tunnel::SshTunnelManager;
use crate::ui::UiSender;
use crate::ui::popup_view;
use crate::ui::theme;
use crate::ui::tray::TrayController;
use crate::ui::window;
use crate::ui::{EguiContextSlot, UiEvent};
use egui::{Key, Modifiers, Pos2, Vec2, ViewportCommand};
pub(crate) use quick_ask::QuickAskState;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};
pub(crate) use thumbnails::build_quick_ask_preview;
use thumbnails::build_toast_thumbnail;

pub(crate) const POPUP_WIDTH: f32 = 448.0;
pub(crate) const QUICK_ASK_POPUP_WIDTH: f32 = POPUP_WIDTH;
pub(crate) const POPUP_HEIGHT_MAX_RESULT: f32 = 520.0;
pub(crate) const QUICK_ASK_HEIGHT_MAX: f32 = 560.0;
pub(crate) const TOAST_WIDTH: f32 = 340.0;
pub(crate) const TOAST_HEIGHT: f32 = 70.0;
const POPUP_HEIGHT_LOADING: f32 = 96.0;
const FOCUS_GRACE_PERIOD: Duration = Duration::from_millis(380);
const TOAST_AUTO_DISMISS: Duration = Duration::from_secs(3);
const POPUP_HIDE_CAPTURE_DELAY: Duration = Duration::from_millis(55);
const COPY_FEEDBACK_DURATION: Duration = Duration::from_millis(1600);
const PIN_REVISION_BIT: u64 = 1 << 63;

pub(crate) enum ToastKind {
    Ready {
        hotkey: String,
        override_print_screen: bool,
    },
    Screenshot {
        saved_path: Option<PathBuf>,
        cropped: Arc<CroppedImage>,
        thumb: egui::TextureHandle,
        /// Replaces the usual title, to say how a scrolling capture ended.
        headline: Option<&'static str>,
    },
    /// A screenshot that could not be saved, offered again until it is delivered or dismissed.
    Unsaved {
        cropped: Arc<CroppedImage>,
        thumb: egui::TextureHandle,
        error: String,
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
        ocr_request_id: u64,
        text: String,
        raw_text: String,
        format_kind: Option<SmartFormatKind>,
        format_badge: Option<&'static str>,
        ai_enhancing: bool,
        local_ocr_pending: bool,
        pending_ai_error: Option<SnipError>,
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

impl PopupContent {
    pub(super) fn is_streaming(&self) -> bool {
        matches!(
            self,
            Self::Loading { .. }
                | Self::Result {
                    is_streaming: true,
                    ..
                }
                | Self::Ocr {
                    ai_enhancing: true,
                    ..
                }
                | Self::Ocr {
                    local_ocr_pending: true,
                    ..
                }
                | Self::QuickAsk(QuickAskState {
                    is_streaming: true,
                    ..
                })
        )
    }

    fn ensure_fonts(&self, ctx: &egui::Context) {
        match self {
            PopupContent::Result { output, .. } => {
                theme::ensure_script_fonts_for_text(ctx, &output.primary_text);
                if let Some(ref orig) = output.original_text {
                    theme::ensure_script_fonts_for_text(ctx, orig);
                }
            }
            PopupContent::Ocr { text, .. } => {
                theme::ensure_script_fonts_for_text(ctx, text);
            }
            PopupContent::QuickAsk(state) => {
                theme::ensure_script_fonts_for_text(ctx, &state.draft);
                if let Some(ref s) = state.streaming_text {
                    theme::ensure_script_fonts_for_text(ctx, s);
                }
                if let Some(last) = state.turns.last() {
                    theme::ensure_script_fonts_for_text(ctx, &last.text);
                }
            }
            PopupContent::Error { title, message }
            | PopupContent::Toast {
                kind: ToastKind::Notice { title, message, .. },
                ..
            } => {
                theme::ensure_script_fonts_for_text(ctx, title);
                theme::ensure_script_fonts_for_text(ctx, message);
            }
            PopupContent::Toast {
                kind: ToastKind::Unsaved { error, .. },
                ..
            } => theme::ensure_script_fonts_for_text(ctx, error),
            _ => {}
        }
    }
}

pub struct SnipPopupApp {
    pub(crate) config: AppConfig,
    config_path: PathBuf,
    config_mtime: Option<SystemTime>,
    ui: UiSender,
    ui_rx: Receiver<UiEvent>,
    http: crate::http::HttpClient,
    ssh_tunnel: SshTunnelManager,
    tray_controller: TrayController,

    snip_overlay: Option<SnipOverlaySession>,
    pins: PinManager,
    prefetch: PrefetchManager,
    recorder: RecordController,
    record_hud: RecordHudViewport,
    scroll: ScrollController,
    scroll_hud: ScrollHud,
    settings: Option<settings::Settings>,
    unsaved_record_base: Option<crate::record::RecordSettings>,
    quit_pending: bool,
    overlay_vp_registered: bool,
    pending_capture: Option<(SnipMode, Instant)>,
    pending_background_toast: Option<(String, String, bool)>,
    pending_config_warning: Option<(String, String)>,
    /// Screenshots that are not on disk or the clipboard, and why, oldest first.
    unsaved: Vec<(Arc<CroppedImage>, String)>,
    visible: bool,
    needs_initial_hide: bool,
    dwm_styled: bool,
    popup_cloak_frames: Option<u8>,
    pub(crate) current_height: f32,
    pub(crate) pinned: bool,
    was_focused: bool,
    opened_at: Instant,
    copied_at: Option<Instant>,

    request_id: u64,
    ocr_copy_request_id: u64,
    active_ask_abort: Option<crate::http::CancelToken>,
    prev_foreground_hwnd: Option<isize>,
    pending_quick_ask_focus: bool,
    pub(crate) active_action: SnipAction,
    pub(crate) last_crop: Option<(Arc<CroppedImage>, u64)>,
    pub(crate) content: PopupContent,
    pub(crate) followup_input: String,
    pub(crate) explain_history: Vec<crate::providers::AskTurn>,
    pub(crate) translation_swapped: bool,
}

impl SnipPopupApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: AppConfig,
        config_path: PathBuf,
        ui_tx: Sender<UiEvent>,
        ui_rx: Receiver<UiEvent>,
        egui_slot: EguiContextSlot,
        tray_controller: TrayController,
    ) -> Self {
        // Snapshot pre-existing orphan `.mp4.part` candidates synchronously BEFORE the UI loop
        // starts so background recovery can never race a newly started recording in this session.
        let orphan_candidates =
            collect_orphaned_partial_candidates(config.record.save_dir.as_deref());
        if !orphan_candidates.is_empty() {
            let rec_ui_tx = ui_tx.clone();
            let rec_slot = Arc::clone(&egui_slot);
            if let Err(err) = std::thread::Builder::new()
                .name("record-orphan-recovery".to_string())
                .spawn(move || {
                    let recovered = recover_orphaned_candidates(orphan_candidates);
                    if !recovered.is_empty() {
                        log::info!(
                            "Recovered {} orphaned recording(s) at startup",
                            recovered.len()
                        );
                        let _ = rec_ui_tx.send(UiEvent::ShowBackgroundToast {
                            title: "Recovered Recording".to_string(),
                            message: format!(
                                "Recovered {} interrupted recording(s) in your Recordings folder.",
                                recovered.len()
                            ),
                            is_warning: false,
                        });
                        crate::ui::wake_ui(&rec_slot);
                    }
                })
            {
                log::warn!("Failed to spawn orphan recording recovery thread: {err}");
            }
        }
        window::remember_root_window();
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

    pub(super) fn with_context(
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

        // Leave `config_mtime` unset until `SnipPopupApp` reads or writes `config.json` itself,
        // so any external edit made between `main.rs` startup load and UI initialization is
        // reconciled on the next `reload_config_if_modified()` rather than masked.
        let recorder = RecordController::new();
        let record_hud = RecordHudViewport::new(recorder.snapshot());

        Self {
            config,
            config_path,
            config_mtime: None,
            ui: UiSender {
                tx: ui_tx,
                slot: egui_slot,
            },
            ui_rx,
            http,
            ssh_tunnel,
            tray_controller,
            snip_overlay: None,
            pins: PinManager::default(),
            prefetch: PrefetchManager::new(),
            recorder,
            record_hud,
            scroll: ScrollController::default(),
            scroll_hud: ScrollHud::default(),
            settings: None,
            unsaved_record_base: None,
            quit_pending: false,
            overlay_vp_registered: false,
            pending_capture: None,
            pending_background_toast: None,
            pending_config_warning: None,
            unsaved: Vec::new(),
            visible: false,
            needs_initial_hide: true,
            dwm_styled: false,
            popup_cloak_frames: None,
            current_height: 160.0,
            pinned: false,
            was_focused: false,
            opened_at: Instant::now(),
            copied_at: None,
            request_id: 0,
            ocr_copy_request_id: 0,
            active_ask_abort: None,
            prev_foreground_hwnd: None,
            pending_quick_ask_focus: false,
            active_action: SnipAction::Translate,
            last_crop: None,
            content: PopupContent::Hidden,
            followup_input: String::new(),
            explain_history: Vec::new(),
            translation_swapped: false,
        }
    }

    fn apply_dwm_styling_once(&mut self) {
        if !self.dwm_styled && window::apply_popup_dwm_styling() {
            self.dwm_styled = true;
        }
    }

    pub(super) fn invalidate_pending_ocr(&mut self) {
        self.ocr_copy_request_id = self.ocr_copy_request_id.wrapping_add(1);
    }

    pub(crate) fn hide_popup(&mut self, ctx: &egui::Context) {
        self.abort_active_ask();
        self.invalidate_pending_ocr();
        self.visible = false;
        self.was_focused = false;
        self.popup_cloak_frames = None;
        self.pending_quick_ask_focus = false;
        self.content = PopupContent::Hidden;
        self.explain_history.clear();
        self.followup_input.clear();
        self.prefetch.cancel_all();
        window::set_popup_cloaked(true);
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        window::restore_foreground_window(self.prev_foreground_hwnd.take());
        if (self.pending_background_toast.is_some()
            || self.pending_config_warning.is_some()
            || !self.unsaved.is_empty())
            && !self.quit_pending
        {
            ctx.request_repaint();
        }
    }

    pub(super) fn show_popup_at(
        &mut self,
        ctx: &egui::Context,
        placement: window::WindowPlacement,
    ) {
        let was_visible = self.visible;
        let is_toast = matches!(self.content, PopupContent::Toast { .. });
        let dpi_crossing =
            was_visible && window::window_dpi_differs("Reticle", placement.rect_phys);
        self.visible = true;
        self.needs_initial_hide = false;
        self.was_focused = false;
        self.opened_at = Instant::now();
        self.current_height = placement.size_logical.y;
        if !was_visible || dpi_crossing {
            // Keep HWND cloaked while Windows maps/resizes/rescales it and OpenGL swaps its first
            // dark frame so the user never sees a white or wrong-DPI flash.
            window::set_popup_cloaked(true);
            self.popup_cloak_frames = Some(0);
        }
        // Move and resize directly in physical pixels BEFORE emitting egui's viewport commands so
        // crossing monitors triggers WM_DPICHANGED synchronously and winit's cached scale_factor
        // already matches the target monitor when InnerSize / OuterPosition run.
        let _ = window::place_window_phys("Reticle", placement.rect_phys, true);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(placement.size_logical));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(placement.pos_logical));
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        if !is_toast {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        let _ = window::apply_popup_dwm_styling();
        ctx.request_repaint();
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    fn popup_size_limits(&self) -> (f32, f32) {
        if matches!(self.content, PopupContent::QuickAsk(_)) {
            (QUICK_ASK_POPUP_WIDTH, QUICK_ASK_HEIGHT_MAX)
        } else {
            (POPUP_WIDTH, POPUP_HEIGHT_MAX_RESULT)
        }
    }

    pub(crate) fn sync_measured_height(&mut self, ctx: &egui::Context, measured_total_h: f32) {
        let (width, max_height) = self.popup_size_limits();
        let target = measured_total_h.clamp(84.0, max_height);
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
        let (width, _) = self.popup_size_limits();
        if reposition || !self.visible {
            let placement = window::compute_popup_placement(ctx, anchor, width, height);
            self.show_popup_at(ctx, placement);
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

    pub(super) fn request_snip(&mut self, ctx: &egui::Context, mode: SnipMode) {
        // The shortcut that starts a snip also ends a scrolling capture, keeping the result.
        if self.scroll.is_active() {
            self.scroll.finish();
            return;
        }
        if self.quit_pending || self.recorder.is_active() {
            log::info!("Recording or shutdown active; ignoring snip overlay request ({mode:?})");
            return;
        }
        if self.snip_overlay.is_some() || self.pending_capture.is_some() {
            log::info!("Snip overlay already active or pending; ignoring duplicate trigger");
            return;
        }
        log::info!(
            "Requesting snip overlay (mode={mode:?}, visible={})",
            self.visible
        );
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

    pub(super) fn apply_merged_config(&mut self, latest: AppConfig, mtime: Option<SystemTime>) {
        let proxy_changed = latest.effective_proxy() != self.config.effective_proxy();
        let ai_changed =
            latest.mode != self.config.mode || latest.ai_provider != self.config.ai_provider;
        if latest.ssh_tunnel != self.config.ssh_tunnel
            && let Err(err) = self.ssh_tunnel.sync(latest.ssh_tunnel.as_ref())
        {
            log::warn!("SSH tunnel sync failed on config merge: {err}");
        }
        if proxy_changed {
            self.http = match try_build_http_client(latest.effective_proxy().as_deref()) {
                Ok(client) => client,
                Err(err) => {
                    log::warn!("Proxy configuration error on config merge: {err}");
                    build_http_client(None)
                }
            };
        }
        self.adopt_config(latest);
        self.config_mtime = mtime;
        if proxy_changed || ai_changed {
            self.prefetch.cancel_all();
        }
    }

    fn adopt_config(&mut self, config: AppConfig) {
        let old = &self.config.ai_provider;
        let new = &config.ai_provider;
        if old.provider != new.provider
            || old.base_url != new.base_url
            || old.api_key != new.api_key
        {
            // Never replay a conversation or its attached image to a new
            // recipient. Stale stream callbacks are fenced by request_id.
            if self.active_action == SnipAction::ExplainCode
                && matches!(
                    self.content,
                    PopupContent::Result { .. } | PopupContent::Loading { .. }
                )
            {
                self.abort_active_ask();
                self.explain_history.clear();
                self.followup_input.clear();
                self.content = PopupContent::Error {
                    title:"AI provider changed".into(),
                    message:"The previous conversation ended. Retry to send only the selection to the updated provider.".into(),
                };
            } else if matches!(&self.content, PopupContent::QuickAsk(state) if !state.turns.is_empty() || state.is_streaming)
            {
                self.abort_active_ask();
                let mut fresh = QuickAskState::new(None, None);
                fresh.error = Some("AI provider changed. Start a new conversation.".into());
                self.content = PopupContent::QuickAsk(fresh);
            }
        }
        if let Some(overlay) = &mut self.snip_overlay {
            overlay.sync_record_settings(&config.record);
        }
        self.unsaved_record_base = None;
        self.config = config;
    }

    fn reload_config_if_modified(&mut self) {
        let pre_mtime = std::fs::metadata(&self.config_path)
            .ok()
            .and_then(|m| m.modified().ok());
        if pre_mtime != self.config_mtime
            && let Ok(latest) = config::load_or_create_at(&self.config_path)
        {
            self.apply_merged_config(latest, pre_mtime);
            self.prefetch.cancel_all();
        }
    }

    fn start_snip_overlay_now(&mut self, ctx: &egui::Context, mode: SnipMode) {
        self.invalidate_pending_ocr();
        self.prefetch.cancel_all();
        self.reload_config_if_modified();
        match capture_virtual_screen() {
            Ok(capture) => {
                let b = capture.bounds();
                // Cloak + pre-size overlay HWND in exact physical pixels before showing so Windows
                // never flashes white and mixed-DPI winit logical commands never shift Monitor 2
                // onto Monitor 1.
                prepare_overlay_window_cloaked(b);
                let session =
                    SnipOverlaySession::new(ctx, capture, mode, self.config.record.clone());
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
        let lines = message
            .lines()
            .map(|s| s.chars().count().div_ceil(40).max(1))
            .sum::<usize>();
        let h = if message.is_empty() {
            50.0
        } else {
            TOAST_HEIGHT + 18.0 * lines.saturating_sub(1).min(5) as f32
        };

        self.present_toast(
            ctx,
            ToastKind::Notice {
                title,
                message,
                is_warning,
            },
            anchor,
            h,
            total,
        );
    }

    fn can_show_background_toast_now(&self) -> bool {
        !self.quit_pending
            && !self.visible
            && self.snip_overlay.is_none()
            && self.pending_capture.is_none()
            && !self.recorder.is_active()
            && !self.scroll.is_active()
    }

    fn show_or_defer_background_toast(
        &mut self,
        ctx: &egui::Context,
        title: String,
        message: String,
        is_warning: bool,
    ) {
        if self.can_show_background_toast_now() {
            self.show_toast(ctx, title, message, is_warning, None);
        } else if !self.quit_pending {
            self.pending_background_toast = Some((title, message, is_warning));
        }
    }

    fn flush_pending_background_toast(&mut self, ctx: &egui::Context) {
        if self.can_show_background_toast_now() {
            if let Some((title, message)) = self.pending_config_warning.take() {
                self.show_toast(ctx, title, message, true, None);
            } else if !self.unsaved.is_empty() {
                self.present_unsaved(ctx);
            } else if let Some((title, message, is_warning)) = self.pending_background_toast.take()
            {
                self.show_toast(ctx, title, message, is_warning, None);
            }
        }
    }

    fn present_toast(
        &mut self,
        ctx: &egui::Context,
        kind: ToastKind,
        anchor: Option<ScreenRect>,
        h: f32,
        total: Duration,
    ) {
        self.abort_active_ask();
        self.invalidate_pending_ocr();
        self.pinned = false;
        self.content = PopupContent::Toast {
            kind,
            total,
            remaining: total,
            last_tick: Instant::now(),
        };
        let placement = window::compute_toast_placement(ctx, anchor, TOAST_WIDTH, h);
        self.show_popup_at(ctx, placement);
    }

    pub(crate) fn pin_copied_toast_image(&mut self, ctx: &egui::Context) {
        if let PopupContent::Toast {
            kind: ToastKind::Screenshot { cropped, .. },
            ..
        } = &self.content
        {
            let img = Arc::clone(cropped);
            self.hide_popup(ctx);
            self.pins.add_pin(ctx, img);
        }
    }

    pub(crate) fn screenshot_action(&mut self, ctx: &egui::Context, command: SnipCommand) {
        let PopupContent::Toast { kind, .. } = &self.content else {
            return;
        };
        match kind {
            // A clipboard that is still busy must not replace the only offer of this image.
            ToastKind::Unsaved { cropped, .. } if command == SnipCommand::CopyImage => {
                self.copy_unsaved(ctx, Arc::clone(cropped));
            }
            ToastKind::Screenshot { cropped, .. } | ToastKind::Unsaved { cropped, .. } => {
                self.execute_cropped_command(ctx, Arc::clone(cropped), command, 0);
            }
            _ => {}
        }
    }

    fn copy_unsaved(&mut self, ctx: &egui::Context, cropped: Arc<CroppedImage>) {
        match clipboard::copy_rgba_image(
            cropped.width as usize,
            cropped.height as usize,
            &cropped.rgba,
        ) {
            Ok(()) => {
                self.release_unsaved(&cropped);
                self.show_screenshot(ctx, cropped, None);
            }
            Err(err) => {
                self.keep_unsaved(cropped, err.to_string());
                self.present_unsaved(ctx);
            }
        }
    }

    /// Adds `cropped` to the screenshots still to be delivered, or updates why it is one.
    fn keep_unsaved(&mut self, cropped: Arc<CroppedImage>, error: String) {
        match self
            .unsaved
            .iter_mut()
            .find(|(kept, _)| Arc::ptr_eq(kept, &cropped))
        {
            Some(entry) => entry.1 = error,
            None => self.unsaved.push((cropped, error)),
        }
    }

    fn release_unsaved(&mut self, cropped: &Arc<CroppedImage>) {
        self.unsaved.retain(|(kept, _)| !Arc::ptr_eq(kept, cropped));
    }

    /// Offers the oldest undelivered screenshot; the next follows once that one is dealt with.
    fn present_unsaved(&mut self, ctx: &egui::Context) {
        let Some((cropped, error)) = self.unsaved.first() else {
            return;
        };
        let (cropped, error) = (Arc::clone(cropped), error.clone());
        let anchor = Some(cropped.screen_rect);
        let thumb = build_toast_thumbnail(ctx, &cropped);
        self.present_toast(
            ctx,
            ToastKind::Unsaved {
                cropped,
                thumb,
                error,
            },
            anchor,
            TOAST_HEIGHT,
            Duration::MAX,
        );
    }

    /// Closes the popup because the user asked to, which also gives up on an unsaved screenshot.
    pub(crate) fn dismiss_popup(&mut self, ctx: &egui::Context) {
        self.forget_dismissed();
        self.hide_popup(ctx);
    }

    fn forget_dismissed(&mut self) {
        if let PopupContent::Toast {
            kind: ToastKind::Unsaved { cropped, .. },
            ..
        } = &self.content
        {
            let cropped = Arc::clone(cropped);
            self.release_unsaved(&cropped);
        }
    }

    fn show_screenshot(
        &mut self,
        ctx: &egui::Context,
        cropped: Arc<CroppedImage>,
        saved_path: Option<PathBuf>,
    ) {
        let anchor = Some(cropped.screen_rect);
        let thumb = build_toast_thumbnail(ctx, &cropped);
        self.present_toast(
            ctx,
            ToastKind::Screenshot {
                cropped,
                thumb,
                saved_path,
                headline: None,
            },
            anchor,
            TOAST_HEIGHT,
            TOAST_AUTO_DISMISS,
        );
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
            SnipOverlayResult::ScrollRequested(request) => {
                self.prefetch.cancel_all();
                self.start_scroll_capture(ctx, request);
            }
            SnipOverlayResult::Completed {
                cropped,
                command,
                doc_revision,
            } => {
                self.execute_cropped_command(ctx, Arc::new(cropped), command, doc_revision);
            }
        }
    }

    fn execute_cropped_command(
        &mut self,
        ctx: &egui::Context,
        cropped: Arc<CroppedImage>,
        command: SnipCommand,
        doc_revision: u64,
    ) {
        if command == SnipCommand::OcrCopy {
            self.start_ocr(ctx, cropped, doc_revision);
            return;
        }
        if !matches!(
            command,
            SnipCommand::Translate | SnipCommand::ExplainCode | SnipCommand::QuickAsk
        ) {
            self.prefetch.cancel_all();
        }

        match execute_snip_command(
            cropped,
            command,
            &self.config,
            self.ocr_copy_request_id,
            &self.ui.tx,
            &self.ui.slot,
        ) {
            ActionOutcome::None => {}
            ActionOutcome::CopiedImage(img) => self.show_screenshot(ctx, img, None),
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
                self.dispatch_processing(ctx, action, true);
            }
        }
    }

    fn render_overlay_viewport(&mut self, ctx: &egui::Context) {
        self.overlay_vp_registered = true;

        if self.snip_overlay.is_some() {
            let (outcome, updated_rec) = {
                let overlay = self.snip_overlay.as_mut().unwrap();
                let builder = overlay.viewport_builder();
                let outcome =
                    ctx.show_viewport_immediate(overlay_viewport_id(), builder, |ui, _| {
                        overlay.ui(ui)
                    });
                let updated_rec = overlay.take_updated_record_settings();
                (outcome, updated_rec)
            };
            if let Some(updated_rec) = updated_rec {
                self.persist_record_settings(updated_rec);
            }
            if let Some(result) = outcome {
                self.snip_overlay = None;
                hide_overlay_viewport(ctx);
                self.handle_overlay_result(ctx, result);
            } else if let Some(ref overlay) = self.snip_overlay {
                let settled = overlay.settled_selection();
                let target_lang = self.config.normalized_target_language();
                if let Some(wait) =
                    self.prefetch
                        .observe_overlay_selection(settled, &target_lang, Instant::now())
                {
                    if wait.is_zero() {
                        if let Some((crop, rev)) = overlay.render_settled_crop() {
                            self.prefetch
                                .start_speculative(crop, rev, &self.config, &self.http);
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
        let fallback = {
            let mut cfg = self.config.clone();
            cfg.target_language = next_lang.clone();
            cfg
        };
        match config::update_config_file_with_mtime(&self.config_path, &fallback, |cfg| {
            cfg.target_language = next_lang.clone();
        }) {
            Ok((merged, mtime)) => self.apply_merged_config(merged, mtime),
            Err(err) => {
                self.config.target_language = next_lang;
                log::warn!("Failed to persist updated target_language: {err}");
            }
        }
        if self.last_crop.is_some() && !matches!(self.content, PopupContent::Error { .. }) {
            self.dispatch_processing(ctx, self.active_action, false);
        }
    }

    pub(crate) fn dispatch_processing(
        &mut self,
        ctx: &egui::Context,
        action: SnipAction,
        reposition: bool,
    ) {
        let Some((crop, _)) = &self.last_crop else {
            return;
        };
        let anchor = Some(crop.screen_rect);
        self.abort_active_ask();
        self.invalidate_pending_ocr();
        self.active_action = action;
        self.explain_history.clear();
        self.followup_input.clear();
        match self.dispatch_action(action) {
            ActionAttach::Ready(output) => {
                let height = self.set_result(output, false);
                self.show_or_resize_popup(ctx, anchor, height, reposition);
            }
            ActionAttach::AttachedStreaming {
                provider_label,
                text_so_far,
            } if !text_so_far.is_empty() => {
                let height = self.set_stream_result(action, provider_label, text_so_far);
                self.show_or_resize_popup(ctx, anchor, height, reposition);
            }
            ActionAttach::AttachedStreaming { .. } | ActionAttach::Miss => {
                self.content = PopupContent::Loading { action };
                self.show_or_resize_popup(ctx, anchor, POPUP_HEIGHT_LOADING, reposition);
            }
        }
    }

    fn dispatch_action(&mut self, action: SnipAction) -> ActionAttach {
        let Some((crop, revision)) = &self.last_crop else {
            return ActionAttach::Miss;
        };
        self.prefetch.dispatch_or_attach_action(
            Arc::clone(crop),
            *revision,
            action,
            &self.config,
            &self.http,
            ActionSubscriber {
                request_id: self.request_id,
                ui: self.ui.clone(),
            },
        )
    }

    fn set_result(&mut self, output: SnipOutput, is_streaming: bool) -> f32 {
        let height = window::estimate_result_height(
            &output,
            !is_streaming && output.primary_text.is_empty(),
        );
        self.translation_swapped = false;
        self.content = PopupContent::Result {
            output,
            is_streaming,
        };
        height
    }

    pub(crate) fn swap_translation(&mut self) {
        if let PopupContent::Result {
            output,
            is_streaming: false,
        } = &mut self.content
            && self.active_action == SnipAction::Translate
            && !output.primary_text.is_empty()
            && let Some(source) = &mut output.original_text
            && !source.trim().is_empty()
        {
            std::mem::swap(&mut output.primary_text, source);
            self.translation_swapped = !self.translation_swapped;
            self.copied_at = None;
        }
    }

    fn set_stream_result(
        &mut self,
        action: SnipAction,
        provider_label: String,
        text: String,
    ) -> f32 {
        let output = SnipOutput {
            primary_text: text,
            original_text: None,
            detected_language: None,
            provider_label,
            warning: None,
            is_markdown: action == SnipAction::ExplainCode,
        };

        self.set_result(output, true)
    }

    fn process_events(&mut self, ctx: &egui::Context) {
        use UiEvent::*;
        let mut saw_recording_error = false;
        loop {
            // Snapshot recorder liveness BEFORE draining: the worker always enqueues its
            // terminal UiEvent before resetting `snapshot` / exiting, so observing
            // `!active_before_drain` guarantees every terminal event was already queued before
            // the loop began.
            let active_before_drain = self.recorder.is_active();
            while let Ok(event) = self.ui_rx.try_recv() {
                match event {
                    AskDelta { request_id, .. }
                    | AskFinished { request_id, .. }
                    | ProcessingDelta { request_id, .. }
                    | ProcessingFinished { request_id, .. }
                        if request_id != self.request_id =>
                    {
                        continue;
                    }
                    TriggerSnip(mode) => self.request_snip(ctx, mode),
                    ToggleRecord => self.handle_toggle_record(ctx),
                    // A window opening now would be stitched into the scrolling capture.
                    TriggerQuickAsk | OpenSettings if self.scroll.is_active() => {
                        log::info!("Scrolling capture active; ignoring window request");
                    }
                    TriggerQuickAsk => self.open_quick_ask_standalone(ctx),
                    ScrollCaptureFinished(outcome) => self.handle_scroll_finished(ctx, outcome),
                    RecordingFinished(result) => {
                        match self.handle_recording_finished(ctx, result) {
                            record::RecordingTerminalAction::Shutdown => return,
                            record::RecordingTerminalAction::ErrorShown => {
                                saw_recording_error = true
                            }
                            record::RecordingTerminalAction::Continue => {}
                        }
                    }
                    RecordingDiscarded => {
                        if self.handle_recording_discarded(ctx) {
                            return;
                        }
                    }
                    AskDelta {
                        provider_label,
                        text,
                        ..
                    } => self.ask_delta(ctx, provider_label, text),
                    AskFinished {
                        provider_label,
                        result,
                        ..
                    } => self.ask_finished(ctx, provider_label, result),
                    OcrCopyFinished {
                        request_id,
                        screen_rect,
                        result,
                    } => {
                        if request_id == self.ocr_copy_request_id {
                            self.present_ocr_result(ctx, screen_rect, request_id, result);
                        }
                    }
                    ProcessingDelta {
                        action,
                        provider_label,
                        text,
                        ..
                    } => self.processing_delta(ctx, action, provider_label, text),
                    ProcessingFinished { action, result, .. } => {
                        self.processing_finished(ctx, action, result)
                    }
                    ConfigUpdated { config, toast } => self.update_config(ctx, *config, toast),
                    ShowReadyToast {
                        hotkey,
                        override_print_screen,
                    } => self.present_toast(
                        ctx,
                        ToastKind::Ready {
                            hotkey,
                            override_print_screen,
                        },
                        None,
                        TOAST_HEIGHT,
                        Duration::from_secs(4),
                    ),
                    ShowToast {
                        title,
                        message,
                        is_warning,
                    } => {
                        // A toast now could end up inside a scrolling capture.
                        if self.scroll.is_active() {
                            self.show_or_defer_background_toast(ctx, title, message, is_warning)
                        } else {
                            self.show_toast(ctx, title, message, is_warning, None)
                        }
                    }
                    ShowBackgroundToast {
                        title,
                        message,
                        is_warning,
                    } => self.show_or_defer_background_toast(ctx, title, message, is_warning),
                    ScreenshotSaveFailed { cropped, message } => {
                        log::warn!("Could not save a screenshot: {message}");
                        self.keep_unsaved(cropped, message);
                        // Over a capture the toast could end up in it, and it must not replace
                        // anything being worked on. It shows once the popup is free.
                        let free =
                            !self.visible || matches!(self.content, PopupContent::Toast { .. });
                        if free
                            && !self.quit_pending
                            && self.snip_overlay.is_none()
                            && !self.recorder.is_active()
                            && !self.scroll.is_active()
                        {
                            self.present_unsaved(ctx);
                        }
                    }
                    ScreenshotSaved { cropped, path } => {
                        self.release_unsaved(&cropped);
                        // Saved either way, so during a scrolling capture only the toast is lost.
                        if !self.scroll.is_active() {
                            self.show_screenshot(ctx, cropped, Some(path))
                        }
                    }
                    CapturePrintScreen => {
                        if let Some(settings) = &mut self.settings {
                            settings.capture_print_screen();
                        }
                    }
                    OpenSettings => self.open_settings(ctx),
                    OpenConfigRequested(path) => window::open_path_in_shell(&path),
                    OpenScreenshotsFolder => self.open_screenshots_folder(ctx),
                    OpenRecordingsFolder => self.open_recordings_folder(ctx),
                    CloseAllPins => self.pins.close_all(ctx),
                    Quit => {
                        if !saw_recording_error {
                            self.begin_quit(ctx);
                        }
                    }
                }
            }
            if self.quit_pending && !saw_recording_error {
                if !active_before_drain {
                    self.complete_shutdown(ctx);
                    return;
                }
                if !self.recorder.is_active() {
                    // Worker transitioned active -> inactive mid-drain; re-drain once to consume
                    // any terminal RecordingFinished(Err) before deciding to shut down.
                    continue;
                }
            }
            break;
        }
    }

    fn open_screenshots_folder(&mut self, ctx: &egui::Context) {
        match save::resolve_save_dir(self.config.save_dir.as_deref()) {
            Ok(dir) => {
                let _ = std::fs::create_dir_all(&dir);
                window::open_path_in_shell(&dir);
            }
            Err(err) => self.show_toast(ctx, "Screenshots Folder", err.to_string(), true, None),
        }
    }

    fn processing_delta(
        &mut self,
        ctx: &egui::Context,
        action: SnipAction,
        provider_label: String,
        text: String,
    ) {
        if action == SnipAction::Ocr {
            self.apply_ai_ocr_delta(ctx, &text);
            return;
        }
        self.active_action = action;
        let anchor = self.last_crop.as_ref().map(|(c, _)| c.screen_rect);
        let was_loading = matches!(self.content, PopupContent::Loading { .. });

        let est_h = self.set_stream_result(action, provider_label, text);
        if !self.visible {
            self.show_or_resize_popup(ctx, anchor, est_h, true);
        } else if was_loading {
            self.sync_measured_height(ctx, est_h);
        }
        ctx.request_repaint();
    }

    fn processing_finished(
        &mut self,
        ctx: &egui::Context,
        action: SnipAction,
        result: Result<SnipOutput, SnipError>,
    ) {
        if action == SnipAction::Ocr {
            self.apply_ai_ocr_final(ctx, result);
            return;
        }
        self.active_action = action;
        let anchor = self.last_crop.as_ref().map(|(c, _)| c.screen_rect);
        match result {
            Ok(output) => {
                let height = self.set_result(output, false);
                if self.visible {
                    self.sync_measured_height(ctx, height);
                    ctx.request_repaint();
                } else {
                    self.show_or_resize_popup(ctx, anchor, height, true);
                }
            }
            Err(err)
                if action == SnipAction::ExplainCode
                    && self
                        .explain_history
                        .last()
                        .is_some_and(|turn| turn.role == crate::providers::AskRole::User) =>
            {
                // Discard partial output, but leave the original answer and
                // failed question in the transcript until the user retries.
                if let PopupContent::Result {
                    output,
                    is_streaming,
                } = &mut self.content
                {
                    *is_streaming = false;
                    output.primary_text.clear();
                    output.warning = Some(format!("Couldn’t answer the follow-up. {err}"));
                    ctx.request_repaint();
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

            Err(err) => {
                let (title, message) = match err {
                    SnipError::UnsupportedAction(msg) => ("API Key Required", msg),
                    other => ("Couldn't Process Snip", other.to_string()),
                };
                self.content = PopupContent::Error {
                    title: title.into(),
                    message,
                };
                self.show_or_resize_popup(ctx, anchor, 176.0, true);
            }
        }
    }

    fn update_config(&mut self, ctx: &egui::Context, config: AppConfig, toast: Option<String>) {
        // Capture pre-read mtime before reading disk so a concurrent write is never masked.
        let pre_mtime = std::fs::metadata(&self.config_path)
            .ok()
            .and_then(|m| m.modified().ok());
        // Prefer the latest valid on-disk config so a delayed tray ConfigUpdated
        // snapshot can never revert newer UI-saved recording/language preferences.
        let config = std::fs::read_to_string(&self.config_path)
            .ok()
            .and_then(|raw| AppConfig::from_json_str(&raw).ok())
            .unwrap_or(config);
        let reloaded = toast.is_some();
        let mut warnings: Vec<_> = toast
            .into_iter()
            .filter(|msg| msg != "Settings reloaded")
            .collect();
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
        self.adopt_config(config);
        self.config_mtime = pre_mtime;
        self.invalidate_pending_ocr();
        self.prefetch.cancel_all();

        if reloaded {
            self.pending_config_warning = None;
        }
        if !warnings.is_empty() {
            let msg = warnings.join("\n");
            let lower = msg.to_ascii_lowercase();
            let title = if lower.contains("hotkey") {
                "Hotkey Conflict"
            } else {
                "Some settings didn’t load"
            };
            self.pending_config_warning = Some((title.into(), msg));
            self.flush_pending_background_toast(ctx);
        } else if reloaded && self.can_show_background_toast_now() {
            self.show_toast(ctx, "Settings reloaded", "", false, None);
        }
    }

    pub(super) fn just_copied(&self) -> bool {
        self.copied_at
            .is_some_and(|t| t.elapsed() < COPY_FEEDBACK_DURATION)
    }

    pub(crate) fn copy_primary_result(&mut self, ctx: &egui::Context) {
        let payload = match &self.content {
            PopupContent::Result { output, .. } => {
                if !output.primary_text.is_empty() {
                    Some(output.primary_text.as_str())
                } else {
                    output.original_text.as_deref()
                }
            }
            PopupContent::Ocr { text, .. } if !text.is_empty() => Some(text.as_str()),
            PopupContent::QuickAsk(state) => state.latest_assistant_text(),
            _ => None,
        };
        if let Some(text) = payload {
            Self::copy_to_clipboard(ctx, text);
            self.copied_at = Some(Instant::now());
        }
    }

    pub(crate) fn copy_to_clipboard(ctx: &egui::Context, text: &str) {
        if cfg!(not(test)) && clipboard::copy_text(text).is_ok() {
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
        self.recorder.poll_finished_worker();
        self.process_events(ctx);
        self.poll_pending_capture(ctx);
        if ctx.input(|i| i.viewport().close_requested()) && self.recorder.is_active() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.begin_quit(ctx);
        }
        if self.quit_pending {
            if self.recorder.is_active() {
                ctx.request_repaint_after(Duration::from_millis(50));
            } else {
                self.process_events(ctx);
            }
        }
        let pin_events = self.pins.drain_pending_events(ctx);
        for ev in pin_events {
            self.execute_cropped_command(ctx, ev.cropped, ev.command, PIN_REVISION_BIT | ev.pin_id);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.ui_frame(ui);
    }
}

impl SnipPopupApp {
    pub(crate) fn ui_frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.recorder.poll_finished_worker();
        self.process_events(&ctx);
        self.poll_pending_capture(&ctx);
        self.render_overlay_viewport(&ctx);
        self.render_settings(&ctx);

        // Render capture-excluded HUDs before the `!self.visible` early return so they stay live
        // and interactive while the root popup window remains hidden.
        if self.record_hud.is_active() {
            for ctrl in self.record_hud.render_and_drain(&ctx) {
                self.recorder.send_control(ctrl);
            }
        }
        self.scroll_hud.render(&ctx);

        let pin_events = self.pins.render_all(&ctx);
        for ev in pin_events {
            self.execute_cropped_command(
                &ctx,
                ev.cropped,
                ev.command,
                PIN_REVISION_BIT | ev.pin_id,
            );
        }

        self.flush_pending_background_toast(&ctx);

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

        if self.handle_input_and_timers(&ctx) {
            self.hide_popup(&ctx);
            return;
        }
        self.content.ensure_fonts(&ctx);
        popup_view::render_popup(self, ui, &ctx);
        self.finish_popup_frame(&ctx, ui.max_rect().height());
    }

    fn handle_input_and_timers(&mut self, ctx: &egui::Context) -> bool {
        let editing_text = ctx.egui_wants_keyboard_input();
        if !editing_text
            && !matches!(self.content, PopupContent::QuickAsk(_))
            && ctx.input(|i| i.key_pressed(Key::Escape))
        {
            self.forget_dismissed();
            return true;
        }
        if !editing_text
            && ctx
                .input(|i| i.modifiers.matches_logically(Modifiers::CTRL) && i.key_pressed(Key::C))
        {
            self.copy_primary_result(ctx);
        }

        if self.content.is_streaming() {
            ctx.request_repaint_after(Duration::from_millis(24));
        }
        if self.tick_toast(ctx) {
            return true;
        }
        if self.just_copied() {
            ctx.request_repaint_after(Duration::from_millis(160));
        }
        let is_toast = matches!(self.content, PopupContent::Toast { .. });
        let is_focused = ctx.input(|i| i.viewport().focused).unwrap_or(false);
        if is_focused {
            self.was_focused = true;
        } else if !is_toast
            && self.settings.is_none()
            && !self.pinned
            && self.was_focused
            && self.opened_at.elapsed() > FOCUS_GRACE_PERIOD
        {
            return true;
        }
        false
    }

    fn tick_toast(&mut self, ctx: &egui::Context) -> bool {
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
            if !hovered && !ctx.egui_wants_keyboard_input() {
                *remaining = remaining.saturating_sub(dt);
                if remaining.is_zero() {
                    return true;
                }
                ctx.request_repaint_after((*remaining).min(Duration::from_millis(150)));
            } else {
                ctx.request_repaint_after(Duration::from_millis(80));
            }
        }

        false
    }

    fn finish_popup_frame(&mut self, ctx: &egui::Context, canvas_h: f32) {
        if let Some(frames) = &mut self.popup_cloak_frames {
            *frames += 1;
            if *frames == 1 {
                let _ = window::apply_popup_dwm_styling();
            }
            let size_synced = (canvas_h - self.current_height).abs() <= 4.0;
            if *frames < 8 && (!size_synced || *frames < 3) {
                ctx.request_repaint();
                return;
            }
            let _ = window::apply_popup_dwm_styling();
            window::set_popup_cloaked(false);
            self.popup_cloak_frames = None;
        }
        if self.pending_quick_ask_focus {
            self.pending_quick_ask_focus = false;
            let _ = window::focus_popup_window();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use std::sync::{Arc, OnceLock, mpsc};

    #[test]
    fn late_ai_ocr_cannot_replace_an_editor_the_user_cleared() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let mut app = SnipPopupApp::with_context(
            &ctx,
            AppConfig::default(),
            std::env::temp_dir().join("reticle-edit-test-config.json"),
            tx,
            rx,
            Arc::default(),
            TrayController::noop(),
        );
        app.content = PopupContent::Ocr {
            ocr_request_id: 1,
            text: String::new(),
            raw_text: "original".into(),
            format_kind: None,
            format_badge: None,
            ai_enhancing: true,
            local_ocr_pending: false,
            pending_ai_error: None,
            user_edited: true,
            is_formatted_view: false,
        };
        app.request_id = 2;
        app.ui.send(UiEvent::ProcessingFinished {
            request_id: 1,
            action: SnipAction::Ocr,
            result: Err(SnipError::NoTextDetected),
        });
        app.process_events(&ctx);
        assert!(app.content.is_streaming());
        app.ui.send(UiEvent::ProcessingDelta {
            request_id: 2,
            action: SnipAction::Ocr,
            provider_label: String::new(),
            text: "partial".into(),
        });
        app.ui.send(UiEvent::ProcessingFinished {
            request_id: 2,
            action: SnipAction::Ocr,
            result: Ok(SnipOutput {
                primary_text: "late result".into(),
                original_text: None,
                detected_language: None,
                provider_label: String::new(),
                warning: None,
                is_markdown: false,
            }),
        });
        app.process_events(&ctx);
        assert!(
            matches!(&app.content, PopupContent::Ocr {text,raw_text,ai_enhancing:false,..}
            if text.is_empty() && raw_text == "original")
        );

        app.request_id = 3;
        app.ui.send(UiEvent::ProcessingFinished {
            request_id: 3,
            action: SnipAction::Ocr,
            result: Err(SnipError::NoTextDetected),
        });
        app.process_events(&ctx);
        assert!(
            matches!(&app.content, PopupContent::Ocr {text,raw_text,ai_enhancing:false,..}
            if text.is_empty() && raw_text == "original")
        );
    }

    #[test]
    fn screenshots_that_cannot_be_saved_are_all_kept_until_dismissed() {
        // A file where the folder should be makes every save fail.
        let blocked = std::env::temp_dir().join(format!("reticle-unsaved-{}", std::process::id()));
        std::fs::write(&blocked, b"").expect("blocking file");
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel::<UiEvent>();
        let slot = Arc::new(OnceLock::new());
        let _ = slot.set(ctx.clone());
        let mut app = SnipPopupApp::with_context(
            &ctx,
            AppConfig {
                save_dir: Some(blocked.to_string_lossy().into_owned()),
                ..AppConfig::default()
            },
            std::env::temp_dir().join("reticle-unsaved-test-config.json"),
            tx,
            rx,
            slot,
            TrayController::noop(),
        );
        let image = || {
            Arc::new(CroppedImage {
                width: 2,
                height: 2,
                rgba: vec![255; 16],
                screen_rect: ScreenRect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 2,
                },
            })
        };
        let (first, second) = (image(), image());
        let offered = |app: &SnipPopupApp, wanted: &Arc<CroppedImage>| {
            matches!(
                &app.content,
                PopupContent::Toast { kind: ToastKind::Unsaved { cropped, .. }, .. }
                    if Arc::ptr_eq(cropped, wanted)
            )
        };
        let frame = |app: &mut SnipPopupApp| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| app.ui_frame(ui));
            out.textures_delta.clear();
        };

        for (waiting, image) in [&first, &second].into_iter().enumerate() {
            app.execute_cropped_command(&ctx, Arc::clone(image), SnipCommand::SavePng, 0);
            // The save happens on a worker thread.
            let until = Instant::now() + Duration::from_secs(10);
            while app.unsaved.len() <= waiting {
                assert!(Instant::now() < until, "the failed save was never reported");
                std::thread::sleep(Duration::from_millis(5));
                app.process_events(&ctx);
            }
            assert!(offered(&app, &first), "the older one stays on offer");
        }

        // A popup closed to make way for something else comes back.
        app.hide_popup(&ctx);
        frame(&mut app);
        assert!(offered(&app, &first));

        app.dismiss_popup(&ctx);
        frame(&mut app);
        assert!(offered(&app, &second));

        app.dismiss_popup(&ctx);
        frame(&mut app);
        assert!(app.unsaved.is_empty() && !app.visible);
        let _ = std::fs::remove_file(&blocked);
    }

    #[test]
    fn autostart_first_frame_hides_root_viewport_when_no_toast_queued() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel::<UiEvent>();
        let slot = Arc::new(OnceLock::new());
        let _ = slot.set(ctx.clone());
        let mut app = SnipPopupApp::with_context(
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

        let mut frame2 = ctx.run_ui(egui::RawInput::default(), |ui| app.ui_frame(ui));
        frame2.textures_delta.clear();
        let root_cmds_2 = &frame2.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(
            !root_cmds_2.contains(&ViewportCommand::Visible(false)),
            "expected Frame 2 not to repeatedly emit ViewportCommand::Visible(false); got {root_cmds_2:?}"
        );
    }

    #[test]
    fn recording_failure_suppresses_quit_in_both_event_orderings() {
        for err_first in [true, false] {
            let ctx = egui::Context::default();
            let (tx, rx) = mpsc::channel::<UiEvent>();
            let slot = Arc::new(OnceLock::new());
            let _ = slot.set(ctx.clone());
            let mut app = SnipPopupApp::with_context(
                &ctx,
                AppConfig::default(),
                std::env::temp_dir().join(format!(
                    "reticle-rec-quit-order-{}-{}.json",
                    err_first,
                    std::process::id()
                )),
                tx.clone(),
                rx,
                slot,
                TrayController::noop(),
            );

            if err_first {
                let _ = tx.send(UiEvent::RecordingFinished(Err(
                    "preserved at C:\\Videos\\clip.mp4.part".into(),
                )));
                let _ = tx.send(UiEvent::Quit);
            } else {
                let _ = tx.send(UiEvent::Quit);
                let _ = tx.send(UiEvent::RecordingFinished(Err(
                    "preserved at C:\\Videos\\clip.mp4.part".into(),
                )));
            }

            let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| app.ui_frame(ui));
            frame.textures_delta.clear();
            let root_cmds = &frame.viewport_output[&egui::ViewportId::ROOT].commands;
            assert!(
                !root_cmds.contains(&ViewportCommand::Close),
                "Quit in same drain as RecordingFinished(Err) (err_first={err_first}) must not close before user sees error toast"
            );
            assert!(!app.quit_pending);
            assert!(matches!(
                &app.content,
                PopupContent::Toast {
                    kind: ToastKind::Notice {
                        title,
                        message,
                        is_warning: true,
                    },
                    ..
                } if title == "Recording Failed" && message.contains("clip.mp4.part")
            ));

            // Subsequent explicit Quit after the failure has been shown closes cleanly.
            let _ = tx.send(UiEvent::Quit);
            let mut frame2 = ctx.run_ui(egui::RawInput::default(), |ui| app.ui_frame(ui));
            frame2.textures_delta.clear();
            let root_cmds_2 = &frame2.viewport_output[&egui::ViewportId::ROOT].commands;
            assert!(
                root_cmds_2.contains(&ViewportCommand::Close),
                "subsequent explicit Quit must shut down cleanly"
            );
        }
    }

    #[test]
    fn persist_record_settings_syncs_external_proxy_changes() {
        let dir =
            std::env::temp_dir().join(format!("reticle-record-merge-proxy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.json");
        let initial = AppConfig::default();
        initial.save_to(&cfg_path).unwrap();

        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let mut app = SnipPopupApp::with_context(
            &ctx,
            initial.clone(),
            cfg_path.clone(),
            tx,
            rx,
            Arc::default(),
            TrayController::noop(),
        );

        let mut external = initial;
        external.record.auto_copy = false;
        external.proxy = Some("http://127.0.0.1:7890".into());
        external.save_to(&cfg_path).unwrap();

        let mut next_rec = app.config.record.clone();
        next_rec.fps = 60;
        app.persist_record_settings(next_rec);

        assert_eq!(app.config.record.fps, 60);
        assert!(!app.settings_for_recording().auto_copy);
        assert!(
            !config::load_or_create_at(&cfg_path)
                .unwrap()
                .record
                .auto_copy
        );
        assert_eq!(app.config.proxy.as_deref(), Some("http://127.0.0.1:7890"));
        assert!(
            app.http.has_http_proxy("127.0.0.1:7890"),
            "live HttpClient must be rebuilt when merged config contains a proxy change"
        );
        assert!(app.unsaved_record_base.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_does_not_mask_external_edit_made_before_with_context() {
        let dir =
            std::env::temp_dir().join(format!("reticle-startup-mtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.json");
        let loaded_at_boot = AppConfig::default();
        loaded_at_boot.save_to(&cfg_path).unwrap();

        // External edit lands on disk after `main.rs` loaded `loaded_at_boot`, BEFORE `with_context`.
        let mut edited = loaded_at_boot.clone();
        edited.proxy = Some("http://127.0.0.1:8899".into());
        edited.save_to(&cfg_path).unwrap();

        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let mut app = SnipPopupApp::with_context(
            &ctx,
            loaded_at_boot,
            cfg_path,
            tx,
            rx,
            Arc::default(),
            TrayController::noop(),
        );
        app.reload_config_if_modified();

        assert_eq!(app.config.proxy.as_deref(), Some("http://127.0.0.1:8899"));
        assert!(
            app.http.has_http_proxy("127.0.0.1:8899"),
            "startup reload must reconcile edits made before UI initialization"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_local_ocr_does_not_overwrite_quick_ask() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let mut app = SnipPopupApp::with_context(
            &ctx,
            AppConfig::default(),
            std::env::temp_dir().join("reticle-stale-ocr-test-config.json"),
            tx,
            rx,
            Arc::default(),
            TrayController::noop(),
        );
        let old_ocr_req = app.ocr_copy_request_id;
        app.open_quick_ask_standalone(&ctx);
        app.ui.send(UiEvent::OcrCopyFinished {
            request_id: old_ocr_req,
            screen_rect: ScreenRect {
                x: 0,
                y: 0,
                width: 100,
                height: 40,
            },
            result: Ok("stale ocr text".into()),
        });
        app.process_events(&ctx);
        assert!(matches!(app.content, PopupContent::QuickAsk(_)));
    }

    #[test]
    fn ai_ocr_suppresses_sentinel_preserves_local_preview_and_surfaces_provider_error() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let mut app = SnipPopupApp::with_context(
            &ctx,
            AppConfig::default(),
            std::env::temp_dir().join("reticle-sentinel-ocr-test-config.json"),
            tx,
            rx,
            Arc::default(),
            TrayController::noop(),
        );
        app.content = PopupContent::Ocr {
            ocr_request_id: 1,
            text: "local preview".into(),
            raw_text: "local preview".into(),
            format_kind: None,
            format_badge: None,
            ai_enhancing: true,
            local_ocr_pending: false,
            pending_ai_error: None,
            user_edited: false,
            is_formatted_view: false,
        };
        app.apply_ai_ocr_delta(&ctx, "```text");
        assert!(matches!(&app.content, PopupContent::Ocr { text, .. } if text == "local preview"));
        app.apply_ai_ocr_delta(&ctx, "```text\nNO_TEXT_");
        assert!(matches!(&app.content, PopupContent::Ocr { text, .. } if text == "local preview"));
        app.apply_ai_ocr_delta(&ctx, "```text\nNO_TEXT_DETECTED\n``");
        assert!(matches!(&app.content, PopupContent::Ocr { text, .. } if text == "local preview"));
        app.apply_ai_ocr_final(&ctx, Err(SnipError::NoTextDetected));
        assert!(matches!(
            &app.content,
            PopupContent::Ocr {
                text,
                ai_enhancing: false,
                ..
            } if text == "local preview"
        ));

        app.content = PopupContent::Ocr {
            ocr_request_id: 2,
            text: String::new(),
            raw_text: String::new(),
            format_kind: None,
            format_badge: None,
            ai_enhancing: true,
            local_ocr_pending: false,
            pending_ai_error: None,
            user_edited: false,
            is_formatted_view: false,
        };
        app.apply_ai_ocr_delta(&ctx, "`inline");
        assert!(matches!(&app.content, PopupContent::Ocr { text, .. } if text == "`inline"));
        app.apply_ai_ocr_delta(&ctx, "NO_TEXT_DETECTED_EXTRA");
        assert!(
            matches!(&app.content, PopupContent::Ocr { text, .. } if text == "NO_TEXT_DETECTED_EXTRA")
        );

        app.content = PopupContent::Ocr {
            ocr_request_id: 3,
            text: String::new(),
            raw_text: String::new(),
            format_kind: None,
            format_badge: None,
            ai_enhancing: true,
            local_ocr_pending: false,
            pending_ai_error: None,
            user_edited: false,
            is_formatted_view: false,
        };
        app.apply_ai_ocr_final(
            &ctx,
            Err(SnipError::ProviderFailed("502 Bad Gateway".into())),
        );
        assert!(matches!(
            &app.content,
            PopupContent::Toast {
                kind: ToastKind::Notice {
                    title,
                    message,
                    is_warning: true,
                },
                ..
            } if title == "OCR Failed" && message.contains("502 Bad Gateway")
        ));
    }

    #[test]
    fn fast_ai_ocr_failure_waits_for_pending_local_ocr_and_defers_toast() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let mut cfg = AppConfig {
            mode: crate::config::ProviderMode::Byok,
            ..Default::default()
        };
        cfg.ai_provider.api_key = "test-key".into();
        let mut app = SnipPopupApp::with_context(
            &ctx,
            cfg,
            std::env::temp_dir().join("reticle-ai-before-local-ocr-test.json"),
            tx,
            rx,
            Arc::default(),
            TrayController::noop(),
        );
        let rect = ScreenRect {
            x: 0,
            y: 0,
            width: 100,
            height: 40,
        };

        // Case 1: fast AI error arrives before local OCR succeeds -> local OCR rescues the card.
        app.ocr_copy_request_id = 10;
        app.content = PopupContent::Ocr {
            ocr_request_id: 10,
            text: String::new(),
            raw_text: String::new(),
            format_kind: None,
            format_badge: None,
            ai_enhancing: true,
            local_ocr_pending: true,
            pending_ai_error: None,
            user_edited: false,
            is_formatted_view: false,
        };
        app.apply_ai_ocr_final(&ctx, Err(SnipError::ProviderFailed("timeout".into())));
        assert_eq!(app.ocr_copy_request_id, 10);
        assert!(matches!(
            &app.content,
            PopupContent::Ocr {
                ai_enhancing: false,
                local_ocr_pending: true,
                pending_ai_error: Some(SnipError::ProviderFailed(_)),
                ..
            }
        ));
        app.present_ocr_result(&ctx, rect, 10, Ok("rescued local text".into()));
        assert!(matches!(
            &app.content,
            PopupContent::Ocr {
                text,
                local_ocr_pending: false,
                pending_ai_error: None,
                ..
            } if text == "rescued local text"
        ));

        // Case 2: fast AI error arrives, then local OCR also returns empty -> deferred OCR Failed toast fires.
        app.ocr_copy_request_id = 11;
        app.content = PopupContent::Ocr {
            ocr_request_id: 11,
            text: String::new(),
            raw_text: String::new(),
            format_kind: None,
            format_badge: None,
            ai_enhancing: true,
            local_ocr_pending: true,
            pending_ai_error: None,
            user_edited: false,
            is_formatted_view: false,
        };
        app.apply_ai_ocr_final(
            &ctx,
            Err(SnipError::ProviderFailed("503 Unavailable".into())),
        );
        app.present_ocr_result(&ctx, rect, 11, Ok(String::new()));
        assert!(matches!(
            &app.content,
            PopupContent::Toast {
                kind: ToastKind::Notice {
                    title,
                    message,
                    is_warning: true,
                },
                ..
            } if title == "OCR Failed" && message.contains("503 Unavailable")
        ));

        // Case 3: partial AI delta arrives, then AI fails before local OCR finishes ->
        // partial unedited text is cleared and local OCR rescues the card.
        app.ocr_copy_request_id = 12;
        app.content = PopupContent::Ocr {
            ocr_request_id: 12,
            text: String::new(),
            raw_text: String::new(),
            format_kind: None,
            format_badge: None,
            ai_enhancing: true,
            local_ocr_pending: true,
            pending_ai_error: None,
            user_edited: false,
            is_formatted_view: false,
        };
        app.apply_ai_ocr_delta(&ctx, "partial");
        assert!(matches!(&app.content, PopupContent::Ocr { text, .. } if text == "partial"));
        app.apply_ai_ocr_final(&ctx, Err(SnipError::ProviderFailed("reset".into())));
        assert!(matches!(
            &app.content,
            PopupContent::Ocr {
                text,
                ai_enhancing: false,
                local_ocr_pending: true,
                pending_ai_error: Some(SnipError::ProviderFailed(_)),
                ..
            } if text.is_empty()
        ));
        app.present_ocr_result(&ctx, rect, 12, Ok("rescued after partial".into()));
        assert!(matches!(
            &app.content,
            PopupContent::Ocr {
                text,
                local_ocr_pending: false,
                pending_ai_error: None,
                ..
            } if text == "rescued after partial"
        ));

        // Case 4 (reverse order): partial AI delta arrives, local OCR succeeds into raw_text
        // without copying because text is non-empty, then AI fails -> restored local preview
        // must be copied and mark copied_at.
        app.ocr_copy_request_id = 13;
        app.copied_at = None;
        app.content = PopupContent::Ocr {
            ocr_request_id: 13,
            text: String::new(),
            raw_text: String::new(),
            format_kind: None,
            format_badge: None,
            ai_enhancing: true,
            local_ocr_pending: true,
            pending_ai_error: None,
            user_edited: false,
            is_formatted_view: false,
        };
        app.apply_ai_ocr_delta(&ctx, "partial");
        app.present_ocr_result(&ctx, rect, 13, Ok("local backup text".into()));
        assert!(app.copied_at.is_none());
        app.apply_ai_ocr_final(&ctx, Err(SnipError::ProviderFailed("disconnect".into())));
        assert!(matches!(
            &app.content,
            PopupContent::Ocr {
                text,
                ai_enhancing: false,
                local_ocr_pending: false,
                pending_ai_error: None,
                ..
            } if text == "local backup text"
        ));
        assert!(
            app.copied_at.is_some(),
            "restored local fallback must copy to clipboard when not previously copied"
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
        let mut app = SnipPopupApp::with_context(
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

    #[test]
    fn background_recovery_toast_defers_while_quick_ask_is_open_and_flushes_on_close() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel::<UiEvent>();
        let slot = Arc::new(OnceLock::new());
        let _ = slot.set(ctx.clone());
        let mut app = SnipPopupApp::with_context(
            &ctx,
            AppConfig::default(),
            std::env::temp_dir().join("reticle-bg-toast-test-config.json"),
            tx.clone(),
            rx,
            slot,
            TrayController::noop(),
        );

        app.open_quick_ask_standalone(&ctx);
        if let PopupContent::QuickAsk(state) = &mut app.content {
            state.draft = "unsent prompt draft".to_string();
            state.is_streaming = true;
        }
        let abort_token = crate::http::CancelToken::new();
        app.active_ask_abort = Some(abort_token.clone());

        tx.send(UiEvent::ShowBackgroundToast {
            title: "Recovered Recording".to_string(),
            message: "Recovered 1 interrupted recording(s) in your Recordings folder.".to_string(),
            is_warning: false,
        })
        .unwrap();
        app.process_events(&ctx);

        assert!(
            !abort_token.is_cancelled(),
            "background recovery toast must not cancel an active Quick Ask request"
        );
        assert!(
            matches!(
                &app.content,
                PopupContent::QuickAsk(state) if state.draft == "unsent prompt draft" && state.is_streaming
            ),
            "background recovery toast must preserve active Quick Ask state"
        );
        assert!(app.pending_background_toast.is_some());

        app.update_config(&ctx, app.config.clone(), Some("Hotkey conflict".into()));
        assert!(app.pending_config_warning.is_some());
        app.update_config(&ctx, app.config.clone(), Some("Settings reloaded".into()));
        assert!(app.pending_config_warning.is_none());
        assert!(app.pending_background_toast.is_some());

        // Closing Quick Ask and running the next frame flushes the deferred recovery toast.
        app.hide_popup(&ctx);
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| app.ui_frame(ui));
        frame.textures_delta.clear();
        assert!(app.pending_background_toast.is_none());
        assert!(app.visible);
        assert!(matches!(
            &app.content,
            PopupContent::Toast {
                kind: ToastKind::Notice { title, is_warning: false, .. },
                ..
            } if title == "Recovered Recording"
        ));
    }

    #[test]
    fn explain_followup_failure_keeps_turns_and_provider_change_resets_them() {
        use crate::providers::{AskRole, AskTurn};
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let mut app = SnipPopupApp::with_context(
            &ctx,
            AppConfig::default(),
            PathBuf::new(),
            tx,
            rx,
            Arc::default(),
            TrayController::noop(),
        );
        app.active_action = SnipAction::ExplainCode;
        app.explain_history = vec![
            AskTurn {
                role: AskRole::Assistant,
                text: "Original answer".into(),
                attachment: None,
            },
            AskTurn {
                role: AskRole::User,
                text: "Question".into(),
                attachment: None,
            },
        ];
        app.set_stream_result(SnipAction::ExplainCode, "Gemini".into(), "partial".into());
        app.processing_finished(
            &ctx,
            SnipAction::ExplainCode,
            Err(SnipError::ProviderFailed("try again".into())),
        );
        assert!(
            matches!(&app.content,PopupContent::Result{output,is_streaming:false} if output.primary_text.is_empty() && output.warning.is_some())
        );
        assert_eq!(app.explain_history.len(), 2);
        let mut next = app.config.clone();
        next.ai_provider.base_url = Some("https://example.org/v1".into());
        let old_request = app.request_id;
        app.adopt_config(next);
        assert!(app.explain_history.is_empty() && app.request_id != old_request);
        assert!(
            matches!(&app.content,PopupContent::Error{title,..} if title=="AI provider changed")
        );
    }
}
