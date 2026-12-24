use super::{PopupContent, SnipPopupApp};
use crate::capture::{CroppedImage, ScreenRect};
use crate::config::ProviderMode;
use crate::ocr_format::{self, SmartFormatKind};
use crate::prefetch::{ActionAttach, OcrAttach};
use crate::providers::byok_ai::strip_outer_code_fence;
use crate::providers::{SnipAction, SnipError, SnipOutput};
use crate::snip::{SnipCommand, execute_snip_command};
use crate::ui::window;
use std::sync::Arc;
use std::time::Instant;

struct OcrPreview {
    text: String,
    kind: Option<SmartFormatKind>,
    badge: Option<&'static str>,
}

impl OcrPreview {
    fn new(raw: &str) -> Self {
        let (text, kind, badge) = ocr_format::format_preview(raw);
        Self { text, kind, badge }
    }
}

fn is_no_text_sentinel_prefix(text: &str) -> bool {
    const SENTINEL: &str = "NO_TEXT_DETECTED";
    let trimmed = text.trim().trim_end_matches('`').trim();
    !trimmed.is_empty()
        && trimmed.len() <= SENTINEL.len()
        && SENTINEL[..trimmed.len()].eq_ignore_ascii_case(trimmed)
}

fn should_suppress_ocr_stream_delta(raw_stream: &str, cleaned: &str) -> bool {
    let trimmed = raw_stream.trim_start();
    if (trimmed.starts_with("```")
        || trimmed.chars().all(|c| c == '`' || c.is_whitespace()))
        && !raw_stream.contains('\n')
    {
        return true;
    }
    cleaned.is_empty() || is_no_text_sentinel_prefix(cleaned)
}

impl SnipPopupApp {
    fn use_ai_ocr(&self) -> bool {
        self.config.mode == ProviderMode::Byok && self.config.has_byok_key()
    }

    fn attach_ocr(&mut self, rect: ScreenRect, revision: u64) -> OcrAttach {
        self.prefetch.attach_or_take_ocr(
            rect,
            revision,
            self.ocr_copy_request_id,
            self.ui.tx.clone(),
            self.ui.slot.clone(),
        )
    }

    pub(super) fn start_ocr(
        &mut self,
        ctx: &egui::Context,
        crop: Arc<CroppedImage>,
        revision: u64,
    ) {
        self.invalidate_pending_ocr();
        self.copied_at = None;
        let ocr_req = self.ocr_copy_request_id;
        let rect = crop.screen_rect;
        self.last_crop = Some((Arc::clone(&crop), revision));
        match self.attach_ocr(rect, revision) {
            OcrAttach::Ready(result) => self.present_ocr_result(ctx, rect, ocr_req, result),
            OcrAttach::AttachedRunning => {
                if self.use_ai_ocr() {
                    self.open_ai_ocr_card_immediately(ctx, Some(rect), ocr_req, true);
                }
            }
            OcrAttach::Miss if self.use_ai_ocr() => {
                self.open_ai_ocr_card_immediately(ctx, Some(rect), ocr_req, true);
                match self.attach_ocr(rect, revision) {
                    OcrAttach::Ready(result) => self.present_ocr_result(ctx, rect, ocr_req, result),
                    OcrAttach::AttachedRunning => {}
                    OcrAttach::Miss => {
                        self.merge_local_preview(ctx, Some(rect), Ok(String::new()));
                    }
                }
            }
            OcrAttach::Miss => {
                self.prefetch.cancel_all();
                execute_snip_command(
                    crop,
                    SnipCommand::OcrCopy,
                    &self.config,
                    ocr_req,
                    &self.ui.tx,
                    &self.ui.slot,
                );
            }
        }
    }

    fn merge_local_preview(
        &mut self,
        ctx: &egui::Context,
        anchor: Option<ScreenRect>,
        result: Result<String, String>,
    ) {
        let deferred_toast = {
            let PopupContent::Ocr {
                text,
                raw_text,
                format_kind,
                format_badge,
                ai_enhancing,
                local_ocr_pending,
                pending_ai_error,
                user_edited,
                is_formatted_view,
                ..
            } = &mut self.content
            else {
                return;
            };
            *local_ocr_pending = false;
            let trimmed = result
                .as_deref()
                .ok()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(trimmed) = trimmed {
                *pending_ai_error = None;
                if raw_text.is_empty() {
                    raw_text.push_str(trimmed);
                }
                if !*user_edited && text.is_empty() {
                    let preview = OcrPreview::new(trimmed);
                    *text = preview.text;
                    *format_kind = preview.kind;
                    *format_badge = preview.badge;
                    *is_formatted_view = preview.badge.is_some();
                    Self::copy_to_clipboard(ctx, text);
                    self.copied_at = Some(Instant::now());
                    let height = window::estimate_ocr_height(text);
                    self.sync_measured_height(ctx, height);
                    ctx.request_repaint();
                }
                None
            } else if !*ai_enhancing && !*user_edited && text.trim().is_empty() {
                Some(pending_ai_error.take())
            } else {
                None
            }
        };
        if let Some(err) = deferred_toast {
            self.show_ocr_terminal_toast(ctx, anchor, err);
        }
    }

    pub(super) fn present_ocr_result(
        &mut self,
        ctx: &egui::Context,
        screen_rect: ScreenRect,
        request_id: u64,
        result: Result<String, String>,
    ) {
        let anchor = Some(screen_rect);

        let use_ai_ocr = self.use_ai_ocr();
        if use_ai_ocr
            && matches!(
                self.content,
                PopupContent::Ocr { ocr_request_id, .. } if ocr_request_id == request_id
            )
        {
            self.merge_local_preview(ctx, anchor, result);
            return;
        }
        let text = match result {
            Ok(text) => text,
            Err(err) => {
                if use_ai_ocr && self.last_crop.is_some() {
                    self.open_ai_ocr_card_immediately(ctx, anchor, request_id, false);
                } else {
                    self.show_toast(ctx, "OCR Failed", err, true, anchor);
                }
                return;
            }
        };
        let trimmed = text.trim();
        if trimmed.is_empty() && !use_ai_ocr {
            self.no_ocr_text(ctx, anchor);
            return;
        }
        let preview = OcrPreview::new(trimmed);
        if !preview.text.is_empty() {
            Self::copy_to_clipboard(ctx, &preview.text);
            self.copied_at = Some(Instant::now());
        }
        let height = window::estimate_ocr_height(&preview.text);
        self.content = PopupContent::Ocr {
            ocr_request_id: request_id,
            text: preview.text,
            raw_text: trimmed.to_owned(),
            format_kind: preview.kind,
            format_badge: preview.badge,
            ai_enhancing: use_ai_ocr && self.last_crop.is_some(),
            local_ocr_pending: false,
            pending_ai_error: None,
            user_edited: false,
            is_formatted_view: preview.badge.is_some(),
        };
        self.show_or_resize_popup(ctx, anchor, height, true);
        if use_ai_ocr {
            self.start_ai_ocr_stream(ctx);
        }
    }

    fn no_ocr_text(&mut self, ctx: &egui::Context, anchor: Option<ScreenRect>) {
        self.show_toast(
            ctx,
            "No Text Detected",
            "Try selecting a larger or higher-contrast region.",
            false,
            anchor,
        );
    }

    fn show_ocr_terminal_toast(
        &mut self,
        ctx: &egui::Context,
        anchor: Option<ScreenRect>,
        error: Option<SnipError>,
    ) {
        match error {
            Some(
                SnipError::ProviderFailed(msg)
                | SnipError::UnsupportedAction(msg)
                | SnipError::OcrFailed(msg),
            ) => self.show_toast(ctx, "OCR Failed", msg, true, anchor),
            _ => self.no_ocr_text(ctx, anchor),
        }
    }

    fn open_ai_ocr_card_immediately(
        &mut self,
        ctx: &egui::Context,
        anchor: Option<ScreenRect>,
        request_id: u64,
        local_ocr_pending: bool,
    ) {
        let height = window::estimate_ocr_height("");
        self.content = PopupContent::Ocr {
            ocr_request_id: request_id,
            text: String::new(),
            raw_text: String::new(),
            format_kind: None,
            format_badge: None,
            ai_enhancing: true,
            local_ocr_pending,
            pending_ai_error: None,
            user_edited: false,
            is_formatted_view: false,
        };
        self.show_or_resize_popup(ctx, anchor, height, true);
        self.start_ai_ocr_stream(ctx);
    }

    fn start_ai_ocr_stream(&mut self, ctx: &egui::Context) {
        if self.last_crop.is_none() {
            return;
        }
        self.request_id = self.request_id.wrapping_add(1);
        match self.dispatch_action(SnipAction::Ocr) {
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

    pub(super) fn apply_ai_ocr_delta(&mut self, ctx: &egui::Context, raw_stream: &str) {
        let cleaned = strip_outer_code_fence(raw_stream);
        if should_suppress_ocr_stream_delta(raw_stream, &cleaned) {
            return;
        }
        if let PopupContent::Ocr {
            text,
            ai_enhancing,
            user_edited,
            ..
        } = &mut self.content
        {
            if *user_edited {
                return;
            }
            *text = cleaned;
            *ai_enhancing = true;
            let est_h = window::estimate_ocr_height(text);
            self.sync_measured_height(ctx, est_h);
            ctx.request_repaint();
        }
    }

    pub(super) fn apply_ai_ocr_final(
        &mut self,
        ctx: &egui::Context,
        result: Result<SnipOutput, SnipError>,
    ) {
        let terminal_toast = {
            let PopupContent::Ocr {
                text,
                raw_text,
                format_kind,
                format_badge,
                ai_enhancing,
                local_ocr_pending,
                pending_ai_error,
                user_edited,
                is_formatted_view,
                ..
            } = &mut self.content
            else {
                ctx.request_repaint();
                return;
            };
            *ai_enhancing = false;
            match result {
                Ok(output) if !output.primary_text.is_empty() && !*user_edited => {
                    *text = output.primary_text;
                    raw_text.clone_from(text);
                    *format_kind = Some(ocr_format::detect_kind(text));
                    *format_badge = Some("AI OCR");
                    *pending_ai_error = None;
                    Self::copy_to_clipboard(ctx, text);
                    self.copied_at = Some(Instant::now());
                    let height = window::estimate_ocr_height(text);
                    self.sync_measured_height(ctx, height);
                    None
                }
                Ok(_) if *user_edited => None,
                Err(err) if *user_edited => {
                    let _ = err;
                    None
                }
                other => {
                    if !raw_text.trim().is_empty() {
                        let preview = OcrPreview::new(raw_text);
                        let needs_copy = *text != preview.text || self.copied_at.is_none();
                        *text = preview.text;
                        *format_kind = preview.kind;
                        *format_badge = preview.badge;
                        *is_formatted_view = preview.badge.is_some();
                        *pending_ai_error = None;
                        if needs_copy {
                            Self::copy_to_clipboard(ctx, text);
                            self.copied_at = Some(Instant::now());
                        }
                        let height = window::estimate_ocr_height(text);
                        self.sync_measured_height(ctx, height);
                        None
                    } else {
                        text.clear();
                        let err = other.err();
                        if *local_ocr_pending {
                            *pending_ai_error = Some(err.unwrap_or(SnipError::NoTextDetected));
                            None
                        } else {
                            Some(err)
                        }
                    }
                }
            }
        };
        if let Some(err) = terminal_toast {
            let anchor = self.last_crop.as_ref().map(|(c, _)| c.screen_rect);
            self.show_ocr_terminal_toast(ctx, anchor, err);
            return;
        }
        ctx.request_repaint();
    }

    fn finish_ocr_edit(&mut self, ctx: &egui::Context) {
        self.copy_primary_result(ctx);
        ctx.request_repaint();
    }

    pub(crate) fn apply_smart_format_ocr(&mut self, ctx: &egui::Context) {
        if let PopupContent::Ocr {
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
            self.finish_ocr_edit(ctx);
        }
    }

    pub(crate) fn apply_join_ocr(&mut self, ctx: &egui::Context) {
        if let PopupContent::Ocr {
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
            self.finish_ocr_edit(ctx);
        }
    }

    pub(crate) fn reset_ocr_text(&mut self, ctx: &egui::Context) {
        if let PopupContent::Ocr {
            text,
            raw_text,
            format_kind,
            format_badge,
            user_edited,
            is_formatted_view,
            ..
        } = &mut self.content
        {
            text.clone_from(raw_text);
            *format_kind = (!text.trim().is_empty()).then(|| ocr_format::detect_kind(text));
            *format_badge = None;
            *user_edited = false;
            *is_formatted_view = false;
            self.finish_ocr_edit(ctx);
        }
    }
}
