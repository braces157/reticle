use super::*;
use crate::record::{
    RecordArtifact, RecordControl, RecordRequest, RecordSettings, resolve_recordings_dir,
};

pub(super) enum RecordingTerminalAction {
    Shutdown,
    ErrorShown,
    Continue,
}

impl SnipPopupApp {
    pub(super) fn show_recording_done_toast(
        &mut self,
        ctx: &egui::Context,
        artifact: RecordArtifact,
    ) {
        let total = Duration::from_secs(8);
        let h = TOAST_HEIGHT;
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
        self.present_toast(
            ctx,
            ToastKind::RecordingDone { artifact, thumb },
            None,
            h,
            total,
        );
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

    pub(super) fn persist_record_settings(&mut self, updated: RecordSettings) {
        let previous = self
            .unsaved_record_base
            .as_ref()
            .unwrap_or(&self.config.record);
        if previous == &updated && self.unsaved_record_base.is_none() {
            return;
        }
        match config::update_config_file_with_mtime(&self.config_path, &self.config, |cfg| {
            // Persist only the controls changed in this frame. A newer Settings
            // save or config-file edit owns every other field.
            macro_rules! apply {
                ($field:ident) => {
                    if previous.$field != updated.$field {
                        cfg.record.$field = updated.$field;
                    }
                };
            }
            apply!(quality);
            apply!(fps);
            apply!(system_audio);
            apply!(mic);
            apply!(countdown_secs);
            apply!(auto_copy);
            apply!(capture_cursor);
        }) {
            Ok((merged, mtime)) => {
                self.apply_merged_config(merged, mtime);
            }
            Err(err) => {
                self.unsaved_record_base
                    .get_or_insert_with(|| self.config.record.clone());
                self.config.record = updated;
                log::warn!("Failed to persist updated record settings (will retry): {err}");
            }
        }
    }

    pub(super) fn complete_shutdown(&mut self, ctx: &egui::Context) {
        self.quit_pending = false;
        self.scroll.wait(Duration::from_secs(1));
        self.record_hud.hide(ctx);
        self.ssh_tunnel.stop();
        self.pins.close_all(ctx);
        self.tray_controller.request_shutdown();
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    pub(super) fn begin_quit(&mut self, ctx: &egui::Context) {
        self.scroll.cancel();
        if self.recorder.is_active() {
            if !self.quit_pending {
                log::info!(
                    "Quit requested while recording; stopping and waiting for MP4 finalization"
                );
                self.quit_pending = true;
                self.snip_overlay = None;
                hide_overlay_viewport(ctx);
                self.recorder.send_control(RecordControl::Stop);
            }
            ctx.request_repaint_after(Duration::from_millis(50));
        } else {
            // Defer shutdown until the active event drain finishes so any queued
            // RecordingFinished(Err) clears `quit_pending` and stays visible.
            self.quit_pending = true;
        }
    }

    pub(super) fn settings_for_recording(&mut self) -> RecordSettings {
        if self.unsaved_record_base.is_some() {
            self.persist_record_settings(self.config.record.clone());
        } else {
            self.reload_config_if_modified();
        }
        self.config.record.clone()
    }

    pub(super) fn start_recording(&mut self, ctx: &egui::Context, mut request: RecordRequest) {
        // Overlay controls are saved as they change. Never reapply an old
        // snapshot at Start, especially after the user opted out of copying.
        request.settings = self.settings_for_recording();
        let target_bounds = request.target.bounds_phys();
        let monitor_bounds = request.target.monitor_rect_phys();
        let hud_ready = self.record_hud.show(ctx, target_bounds, monitor_bounds);
        match self.recorder.start(
            request,
            Some(hud_ready),
            self.ui.tx.clone(),
            Arc::clone(&self.ui.slot),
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

    pub(super) fn handle_toggle_record(&mut self, ctx: &egui::Context) {
        if self.quit_pending || self.scroll.is_active() {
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

    pub(super) fn handle_recording_finished(
        &mut self,
        ctx: &egui::Context,
        result: Result<RecordArtifact, String>,
    ) -> RecordingTerminalAction {
        self.record_hud.hide(ctx);
        self.tray_controller.set_recording(false);
        self.recorder.poll_finished_worker();
        match result {
            Ok(artifact) => {
                if self.quit_pending {
                    self.complete_shutdown(ctx);
                    return RecordingTerminalAction::Shutdown;
                }
                self.show_recording_done_toast(ctx, artifact);
                RecordingTerminalAction::Continue
            }
            Err(err) => {
                // Never silently vanish if finalization failed during Quit — show error
                // so the user sees any preserved `.part` path.
                self.quit_pending = false;
                self.show_toast(ctx, "Recording Failed", err, true, None);
                RecordingTerminalAction::ErrorShown
            }
        }
    }

    /// Returns `true` if shutdown completed and event processing should stop.
    pub(super) fn handle_recording_discarded(&mut self, ctx: &egui::Context) -> bool {
        self.record_hud.hide(ctx);
        self.tray_controller.set_recording(false);
        self.recorder.poll_finished_worker();
        if self.quit_pending {
            self.complete_shutdown(ctx);
            return true;
        }
        self.show_toast(
            ctx,
            "Recording Discarded",
            "Recording cancelled and temporary file removed.",
            false,
            None,
        );
        false
    }

    pub(super) fn open_recordings_folder(&mut self, ctx: &egui::Context) {
        match resolve_recordings_dir(self.config.record.save_dir.as_deref()) {
            Ok(dir) => {
                let _ = std::fs::create_dir_all(&dir);
                window::open_path_in_shell(&dir);
            }
            Err(err) => self.show_toast(ctx, "Recordings Folder", err, true, None),
        }
    }
}
