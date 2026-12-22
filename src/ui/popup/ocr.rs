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
    let trimmed = text.trim();
    !trimmed.is_empty()
        && trimmed.len() <= SENTINEL.len()
        && SENTINEL[..trimmed.len()].eq_ignore_ascii_case(trimmed)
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
        let ocr_req = self.ocr_copy_request_id;
        let rect = crop.screen_rect;
        self.last_crop = Some((Arc::clone(&crop), revision));
        match self.attach_ocr(rect, revision) {
            OcrAttach::Ready(result) => self.present_ocr_result(ctx, rect, ocr_req, result),
            OcrAttach::AttachedRunning => {
                if self.use_ai_ocr() {
                    self.open_ai_ocr_card_immediately(ctx, Some(rect), ocr_req);
                }
            }
            OcrAttach::Miss if self.use_ai_ocr() => {
                self.open_ai_ocr_card_immediately(ctx, Some(rect), ocr_req);
                if let OcrAttach::Ready(result) = self.attach_ocr(rect, revision) {
                    self.present_ocr_result(ctx, rect, ocr_req, result);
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

    fn merge_local_preview(&mut self, ctx: &egui::Context, local: &str) {
        let PopupContent::Ocr {
            text,
            raw_text,
            format_kind,
            format_badge,
            ai_enhancing,
            user_edited,
            is_formatted_view,
            ..
        } = &mut self.content
        else {
            return;
        };
        let trimmed = local.trim();
        if trimmed.is_empty() {
            return;
        }
        if raw_text.is_empty() {
            raw_text.push_str(trimmed);
        }
        if !*ai_enhancing || *user_edited || !text.is_empty() {
            return;
        }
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
            if let Ok(local) = result {
                self.merge_local_preview(ctx, &local);
            }
            return;
        }
        let text = match result {
            Ok(text) => text,
            Err(err) => {
                if use_ai_ocr && self.last_crop.is_some() {
                    self.open_ai_ocr_card_immediately(ctx, anchor, request_id);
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

    fn open_ai_ocr_card_immediately(
        &mut self,
        ctx: &egui::Context,
        anchor: Option<ScreenRect>,
        request_id: u64,
    ) {
        let height = window::estimate_ocr_height("");
        self.content = PopupContent::Ocr {
            ocr_request_id: request_id,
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
        if cleaned.is_empty() || is_no_text_sentinel_prefix(&cleaned) {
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
                Ok(output) if !output.primary_text.is_empty() && !*user_edited => {
                    *text = output.primary_text;
                    raw_text.clone_from(text);
                    *format_kind = Some(ocr_format::detect_kind(text));
                    *format_badge = Some("AI OCR");
                    Self::copy_to_clipboard(ctx, text);
                    self.copied_at = Some(Instant::now());
                    let height = window::estimate_ocr_height(text);
                    self.sync_measured_height(ctx, height);
                }
                Err(
                    SnipError::ProviderFailed(msg)
                    | SnipError::UnsupportedAction(msg)
                    | SnipError::OcrFailed(msg),
                ) if !*user_edited && text.trim().is_empty() => {
                    let anchor = self.last_crop.as_ref().map(|(c, _)| c.screen_rect);
                    self.show_toast(ctx, "OCR Failed", msg, true, anchor);
                    return;
                }
                _ if !*user_edited && text.trim().is_empty() => {
                    let anchor = self.last_crop.as_ref().map(|(c, _)| c.screen_rect);
                    self.no_ocr_text(ctx, anchor);
                    return;
                }
                _ => {}
            }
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
