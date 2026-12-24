use super::{
    PopupContent, QUICK_ASK_POPUP_WIDTH, QuickAskPreview, SnipPopupApp, build_quick_ask_preview,
};
use crate::capture::{CroppedImage, ScreenRect};
use crate::clipboard;
use crate::prefetch::EncodedVisionAsset;
use crate::providers::byok_ai::{ByokAiProvider, default_ask_system_prompt};
use crate::providers::{AskAttachment, AskRequest, AskRole, AskTurn, SnipAction, SnipError};
use crate::providers::{DeltaCallback, SnipInput, SnipProvider};
use crate::ui::{UiEvent, UiSender, window};
use egui::Vec2;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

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

#[derive(Default)]
struct StreamText {
    text: String,
    sent_at: Option<Instant>,
}

impl StreamText {
    fn append(&mut self, chunk: &str, now: Instant) -> Option<String> {
        if chunk.is_empty() {
            return None;
        }
        self.text.push_str(chunk);
        if self.sent_at.is_some_and(|previous| {
            now.saturating_duration_since(previous) < Duration::from_millis(30)
        }) {
            return None;
        }
        self.sent_at = Some(now);
        Some(self.text.clone())
    }
}

fn streaming_deltas(
    ui: UiSender,
    event: impl Fn(String) -> UiEvent + Send + Sync + 'static,
) -> DeltaCallback {
    let stream = Mutex::new(StreamText::default());
    Arc::new(move |chunk| {
        let snapshot = stream
            .lock()
            .ok()
            .and_then(|mut stream| stream.append(chunk, Instant::now()));
        if let Some(text) = snapshot {
            ui.send(event(text));
        }
    })
}

fn encode_image(crop: &CroppedImage) -> Result<EncodedVisionAsset, String> {
    let (jpeg, w, h) = crop
        .encode_vision_jpeg_sized(
            crate::capture::VISION_EDGE_DEFAULT,
            crate::capture::VISION_QUALITY_DEFAULT,
        )
        .map_err(|e| e.to_string())?;
    let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &jpeg);
    Ok(EncodedVisionAsset {
        jpeg_len: jpeg.len(),
        b64: Arc::new(b64),
        dims: (w, h),
    })
}

struct Attachment {
    content: AskAttachment,
    preview: Option<QuickAskPreview>,
}

impl Attachment {
    fn image(ctx: &egui::Context, crop: &CroppedImage, b64: Arc<String>, source: &str) -> Self {
        Self {
            content: AskAttachment::Image {
                b64,
                mime: "image/jpeg",
                label: format!("{source} ({}×{})", crop.width, crop.height),
            },
            preview: Some(build_quick_ask_preview(
                ctx,
                crop.width,
                crop.height,
                &crop.rgba,
            )),
        }
    }

    fn clipboard(ctx: &egui::Context) -> Result<Self, String> {
        match clipboard::read_clipboard_content() {
            Ok(Some(clipboard::ClipboardContent::Text(content))) => {
                let label = format!("Clipboard ({} chars)", content.chars().count());
                Ok(Self {
                    content: AskAttachment::Text { content, label },
                    preview: None,
                })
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

                let image = encode_image(&tmp)
                    .map_err(|e| format!("Could not encode clipboard image: {e}"))?;
                Ok(Self::image(ctx, &tmp, image.b64, "Clipboard"))
            }
            Ok(None) => Err("Clipboard is empty (no text or image found).".to_owned()),
            Err(err) => Err(format!("Could not read clipboard: {err}")),
        }
    }
}

impl QuickAskState {
    fn attach(&mut self, result: Result<Attachment, String>) {
        match result {
            Ok(attachment) => {
                self.pending_attachment = Some(attachment.content);
                self.pending_preview = attachment.preview;
                self.error = None;
            }
            Err(err) => self.error = Some(err),
        }
        self.needs_input_focus = true;
    }
}

fn archive_followup(turns: &mut Vec<AskTurn>, answer: &str, question: &str) -> String {
    if answer.is_empty() && turns.last().is_some_and(|turn| turn.role == AskRole::User) {
        // A retry replaces the unanswered question instead of duplicating it.
        turns.pop();
    } else {
        turns.push(AskTurn {
            role: AskRole::Assistant,
            text: answer.into(),
            attachment: None,
        });
    }
    let previous = turns
        .iter()
        .map(|turn| match turn.role {
            AskRole::User => format!("Question: {}", turn.text),
            AskRole::Assistant => format!("Answer: {}", turn.text),
        })
        .collect::<Vec<_>>()
        .join("\n");
    turns.push(AskTurn {
        role: AskRole::User,
        text: question.into(),
        attachment: None,
    });
    previous
}

impl SnipPopupApp {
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

    pub(super) fn ask_delta(&mut self, ctx: &egui::Context, provider_label: String, text: String) {
        if let PopupContent::QuickAsk(state) = &mut self.content {
            state.provider_label = Some(provider_label);
            state.streaming_text = Some(text);
            state.is_streaming = true;
            state.needs_scroll_to_bottom = true;
        }
        ctx.request_repaint();
    }

    pub(super) fn ask_finished(
        &mut self,
        ctx: &egui::Context,
        provider_label: String,
        result: Result<String, SnipError>,
    ) {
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

    pub(crate) fn submit_explain_followup(&mut self, ctx: &egui::Context) {
        let question = self.followup_input.trim().to_string();
        if question.is_empty() || self.content.is_streaming() {
            return;
        }
        let Some((crop, doc_revision)) = self.last_crop.clone() else {
            return;
        };
        if !self.config.has_byok_key() {
            self.open_ai_settings(ctx);
            return;
        }
        let PopupContent::Result { output, .. } = &self.content else {
            return;
        };
        let label = output.provider_label.clone();
        self.followup_input.clear();
        let previous = archive_followup(&mut self.explain_history, &output.primary_text, &question);
        let target_lang = self.config.normalized_target_language();
        let prompt = format!(
            "You are a sharp senior software engineer answering a follow-up question in `{target_lang}` using concise GitHub-flavored Markdown about this code screenshot.\n\n\
             Previous explanation:\n{previous}\n\n\
             Follow-up question: {question}\n\n\
             Answer directly and concisely with inline `code` and short bullets or code snippets as needed."
        );
        self.abort_active_ask();
        let req_id = self.request_id;
        self.active_action = SnipAction::ExplainCode;
        self.set_stream_result(SnipAction::ExplainCode, label, String::new());

        let provider = ByokAiProvider::new(self.http.clone(), self.config.ai_provider.clone());
        let provider_label = provider.label();
        let cached = self
            .prefetch
            .cached_vision_asset(crop.screen_rect, doc_revision);
        let ui = self.ui.clone();
        let on_delta = streaming_deltas(ui.clone(), move |text| UiEvent::ProcessingDelta {
            request_id: req_id,
            action: SnipAction::ExplainCode,
            provider_label: provider_label.clone(),
            text,
        });
        let cancel = crate::http::CancelToken::new();
        self.active_ask_abort = Some(cancel.clone());
        std::thread::spawn(move || {
            let result = cached
                .map_or_else(|| encode_image(&crop), Ok)
                .map_err(SnipError::ProviderFailed)
                .and_then(|asset| {
                    let mut input = SnipInput::from_preencoded_jpeg(
                        asset.b64,
                        asset.dims,
                        asset.jpeg_len,
                        None,
                        SnipAction::ExplainCode,
                        target_lang,
                    );
                    input.custom_prompt = Some(prompt);
                    provider.process_streaming(input, on_delta, Some(&cancel))
                });
            ui.send(UiEvent::ProcessingFinished {
                request_id: req_id,
                action: SnipAction::ExplainCode,
                result,
            });
        });
        ctx.request_repaint();
    }

    fn snip_attachment(
        &self,
        ctx: &egui::Context,
        crop: &CroppedImage,
        revision: u64,
    ) -> Result<Attachment, String> {
        let image = self
            .prefetch
            .cached_vision_asset(crop.screen_rect, revision)
            .map_or_else(|| encode_image(crop), Ok)?;
        Ok(Attachment::image(ctx, crop, image.b64, "Snip"))
    }

    pub(crate) fn open_quick_ask_standalone(&mut self, ctx: &egui::Context) {
        let summoned_at = Instant::now();
        self.abort_active_ask();
        self.invalidate_pending_ocr();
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
        crop: Arc<CroppedImage>,
        doc_revision: u64,
    ) {
        let summoned_at = Instant::now();
        self.abort_active_ask();
        self.invalidate_pending_ocr();
        self.reload_config_if_modified();
        let anchor = Some(crop.screen_rect);

        let mut state = QuickAskState::new(None, Some(summoned_at));
        let attachment = self
            .snip_attachment(ctx, &crop, doc_revision)
            .map_err(|err| format!("Could not attach snip image: {err}"));
        self.prefetch.cancel_all();
        state.attach(attachment);
        self.last_crop = Some((crop, doc_revision));
        self.copied_at = None;
        self.content = PopupContent::QuickAsk(state);
        self.show_or_resize_popup(ctx, anchor, 260.0, true);
        self.pending_quick_ask_focus = true;
        let _ = window::focus_popup_window();
    }

    pub(crate) fn attach_clipboard_to_quick_ask(&mut self, ctx: &egui::Context) {
        if let PopupContent::QuickAsk(state) = &mut self.content {
            state.attach(Attachment::clipboard(ctx));
        }
        ctx.request_repaint();
    }

    pub(crate) fn attach_last_snip_to_quick_ask(&mut self, ctx: &egui::Context) {
        let attachment = match &self.last_crop {
            Some((crop, revision)) => self
                .snip_attachment(ctx, crop, *revision)
                .map_err(|err| format!("Could not attach last snip: {err}")),
            None => Err("No recent snip available yet.".to_owned()),
        };
        if let PopupContent::QuickAsk(state) = &mut self.content {
            state.attach(attachment);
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
                state.error = Some("Add an API key in Settings to use Ask.".to_string());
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
            max_tokens: 4096,
            temperature: 0.3,
        };
        let provider = ByokAiProvider::new(self.http.clone(), self.config.ai_provider.clone());
        let provider_label = provider.label();

        let ui = self.ui.clone();
        let label = provider_label.clone();
        let on_delta = streaming_deltas(ui.clone(), move |text| UiEvent::AskDelta {
            request_id: req_id,
            provider_label: label.clone(),
            text,
        });
        let cancel = crate::http::CancelToken::new();
        self.active_ask_abort = Some(cancel.clone());
        std::thread::spawn(move || {
            let result = provider
                .ask_streaming(req, on_delta, Some(&cancel))
                .map(|(text, _)| text);
            ui.send(UiEvent::AskFinished {
                request_id: req_id,
                provider_label,
                result,
            });
        });
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_first_chunk_then_accumulates_until_thirty_ms() {
        let mut stream = StreamText::default();
        let start = Instant::now();
        assert_eq!(stream.append("", start), None);
        assert_eq!(stream.append("a", start).as_deref(), Some("a"));
        assert_eq!(stream.append("b", start + Duration::from_millis(29)), None);
        assert_eq!(
            stream
                .append("c", start + Duration::from_millis(30))
                .as_deref(),
            Some("abc")
        );
        assert_eq!(stream.append("d", start + Duration::from_millis(31)), None);
    }
}

#[test]
fn retry_reuses_failed_question_without_duplicating_turns() {
    let mut turns = Vec::new();
    archive_followup(&mut turns, "original", "first?");
    let first = archive_followup(&mut turns, "answer", "second?");
    assert_eq!(first, "Answer: original\nQuestion: first?\nAnswer: answer");
    assert_eq!(archive_followup(&mut turns, "", "second?"), first);
    assert_eq!(turns.len(), 4);
}
