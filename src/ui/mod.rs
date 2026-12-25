pub mod brand;
mod ocr_highlight;
pub mod popup;
mod popup_view;
pub mod theme;
pub mod tray;
pub(crate) mod window;

use crate::capture::ScreenRect;
use crate::config::AppConfig;
use crate::providers::{SnipAction, SnipError, SnipOutput};
use crate::record::RecordArtifact;
use crate::snip::SnipMode;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, mpsc::Sender};

pub type EguiContextSlot = Arc<OnceLock<egui::Context>>;

pub fn wake_ui(slot: &EguiContextSlot) {
    if let Some(ctx) = slot.get() {
        ctx.request_repaint();
    }
}

/// [`wake_ui`] for something the user is waiting on, such as a hotkey press or a finished result,
/// which would otherwise wait 100 ms while the popup is hidden. Not for frequent progress updates.
pub fn wake_ui_now(slot: &EguiContextSlot) {
    wake_ui(slot);
    window::nudge_hidden_root();
}

#[derive(Clone)]
pub(crate) struct UiSender {
    pub(crate) tx: Sender<UiEvent>,
    pub(crate) slot: EguiContextSlot,
}

impl UiSender {
    #[cfg(test)]
    pub(crate) fn new(tx: Sender<UiEvent>, slot: EguiContextSlot) -> Self {
        Self { tx, slot }
    }

    pub(crate) fn send(&self, event: UiEvent) {
        let _ = self.tx.send(event);
        wake_ui_now(&self.slot);
    }

    pub(crate) fn toast(&self, title: &str, message: impl Into<String>, is_warning: bool) {
        self.send(UiEvent::ShowToast {
            title: title.into(),
            message: message.into(),
            is_warning,
        });
    }
}

#[derive(Debug)]
pub enum UiEvent {
    TriggerSnip(SnipMode),
    ToggleRecord,
    TriggerQuickAsk,
    RecordingFinished(Result<RecordArtifact, String>),
    RecordingDiscarded,
    ScrollCaptureFinished(crate::scroll::ScrollOutcome),
    OcrCopyFinished {
        request_id: u64,
        screen_rect: ScreenRect,
        result: Result<String, String>,
    },
    ProcessingDelta {
        request_id: u64,
        action: SnipAction,
        provider_label: String,
        text: String,
    },
    ProcessingFinished {
        request_id: u64,
        action: SnipAction,
        result: Result<SnipOutput, SnipError>,
    },
    AskDelta {
        request_id: u64,
        provider_label: String,
        text: String,
    },
    AskFinished {
        request_id: u64,
        provider_label: String,
        result: Result<String, SnipError>,
    },
    ConfigUpdated {
        config: Box<AppConfig>,
        toast: Option<String>,
    },
    ShowReadyToast {
        hotkey: String,
        override_print_screen: bool,
    },
    ShowToast {
        title: String,
        message: String,
        is_warning: bool,
    },
    ShowBackgroundToast {
        title: String,
        message: String,
        is_warning: bool,
    },
    ScreenshotSaved {
        cropped: Arc<crate::capture::CroppedImage>,
        path: PathBuf,
    },
    /// The image comes back, so a failed save does not lose it.
    ScreenshotSaveFailed {
        cropped: Arc<crate::capture::CroppedImage>,
        message: String,
    },
    CapturePrintScreen,
    OpenSettings,
    OpenConfigRequested(PathBuf),
    OpenScreenshotsFolder,
    OpenRecordingsFolder,
    CloseAllPins,
    Quit,
}
