use super::*;
use crate::scroll::{EndReason, ScrollOutcome, ScrollRequest};

/// Long enough to notice that the capture ended and reach for Save.
const SCROLL_TOAST_DISMISS: Duration = Duration::from_secs(8);

impl EndReason {
    /// The notification's title, which says how the capture ended.
    pub(crate) fn headline(self) -> &'static str {
        match self {
            Self::ReachedEnd => "Copied · full length",
            Self::Stopped => "Copied to clipboard",
            Self::SizeLimit => "Copied · size limit",
            Self::LostTrack => "Copied · cut short",
            Self::NothingScrolled => "Copied · didn’t scroll",
        }
    }
}

impl SnipPopupApp {
    pub(super) fn start_scroll_capture(&mut self, ctx: &egui::Context, request: ScrollRequest) {
        log::info!("Starting scrolling capture of {:?}", request.region);
        match self.scroll.start(request, self.ui.clone()) {
            Ok(status) => self.scroll_hud.show(ctx, request, status),
            Err(err) => self.show_toast(ctx, "Scrolling Capture Failed", err, true, None),
        }
    }

    pub(super) fn handle_scroll_finished(&mut self, ctx: &egui::Context, outcome: ScrollOutcome) {
        // Cancel still counts when it is clicked after the worker has finished the image.
        let discarded = self.scroll.cancel_requested();
        self.scroll.clear();
        self.scroll_hud.hide(ctx);
        match outcome {
            ScrollOutcome::Captured { .. } if discarded => {
                log::info!("Scrolling capture cancelled");
            }
            ScrollOutcome::Captured { image, reason } => {
                log::info!(
                    "Scrolling capture finished: {}x{} ({reason:?})",
                    image.width,
                    image.height
                );
                if !self.quit_pending {
                    self.deliver_scroll_capture(ctx, image, reason);
                }
            }
            ScrollOutcome::Cancelled => log::info!("Scrolling capture cancelled"),
            ScrollOutcome::Failed(message) => {
                log::error!("Scrolling capture failed: {message}");
                self.show_toast(ctx, "Scrolling Capture Failed", message, true, None);
            }
        }
    }

    fn deliver_scroll_capture(
        &mut self,
        ctx: &egui::Context,
        image: Arc<CroppedImage>,
        reason: EndReason,
    ) {
        if let Err(err) =
            clipboard::copy_rgba_image(image.width as usize, image.height as usize, &image.rgba)
        {
            // Unlike a snip of the frozen desktop, this cannot simply be taken again.
            log::warn!("Saving the scrolling capture because the clipboard failed: {err}");
            self.execute_cropped_command(ctx, image, SnipCommand::SavePng, 0);
            return;
        }
        let anchor = Some(image.screen_rect);
        let thumb = build_toast_thumbnail(ctx, &image);
        self.present_toast(
            ctx,
            ToastKind::Screenshot {
                saved_path: None,
                cropped: image,
                thumb,
                headline: Some(reason.headline()),
            },
            anchor,
            TOAST_HEIGHT,
            SCROLL_TOAST_DISMISS,
        );
    }
}
