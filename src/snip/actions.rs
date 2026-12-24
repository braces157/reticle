use crate::capture::{CroppedImage, encode_rgba_to_png};
use crate::clipboard;
use crate::config::AppConfig;
use crate::ocr;
use crate::providers::SnipAction;
use crate::snip::SnipCommand;
use crate::snip::save;
use crate::ui::{EguiContextSlot, UiEvent, wake_ui};
use std::sync::Arc;
use std::sync::mpsc::Sender;

pub enum ActionOutcome {
    None,
    CopiedImage(Arc<CroppedImage>),
    Toast {
        title: String,
        message: String,
        is_warning: bool,
    },
    PinImage(Arc<CroppedImage>),
    OpenQuickAsk(Arc<CroppedImage>),
    ProcessCrop {
        crop: Arc<CroppedImage>,
        action: SnipAction,
    },
}

pub fn execute_snip_command(
    cropped: Arc<CroppedImage>,
    command: SnipCommand,
    config: &AppConfig,
    ocr_request_id: u64,
    ui_tx: &Sender<UiEvent>,
    egui_slot: &EguiContextSlot,
) -> ActionOutcome {
    match command {
        // Scrolling capture starts from the overlay; it never acts on an existing crop.
        SnipCommand::Cancel | SnipCommand::ScrollCapture => ActionOutcome::None,
        SnipCommand::PinToScreen => ActionOutcome::PinImage(cropped),
        SnipCommand::CopyImage => match clipboard::copy_rgba_image(
            cropped.width as usize,
            cropped.height as usize,
            &cropped.rgba,
        ) {
            Ok(()) => ActionOutcome::CopiedImage(cropped),
            Err(err) => ActionOutcome::Toast {
                title: "Clipboard Busy".to_string(),
                message: format!("{err}. Try again or use Save (Ctrl+S)."),
                is_warning: true,
            },
        },
        SnipCommand::SavePng => {
            let save_dir = config.save_dir.clone();
            let tx = ui_tx.clone();
            let slot = Arc::clone(egui_slot);
            std::thread::spawn(move || {
                let event = match encode_rgba_to_png(cropped.width, cropped.height, &cropped.rgba)
                    .map_err(|e| e.to_string())
                    .and_then(|png| {
                        save::save_png_bytes(save_dir.as_deref(), &png).map_err(|e| e.to_string())
                    }) {
                    Ok(path) => UiEvent::ScreenshotSaved { cropped, path },
                    Err(message) => UiEvent::ShowToast {
                        title: "Couldn’t save screenshot".into(),
                        message,
                        is_warning: true,
                    },
                };
                let _ = tx.send(event);
                wake_ui(&slot);
            });
            ActionOutcome::None
        }
        SnipCommand::OcrCopy => {
            let tx = ui_tx.clone();
            let slot = Arc::clone(egui_slot);
            let screen_rect = cropped.screen_rect;
            std::thread::spawn(move || {
                let res = ocr::extract_text_from_rgba(cropped.width, cropped.height, &cropped.rgba)
                    .map_err(|e| e.to_string());
                let _ = tx.send(UiEvent::OcrCopyFinished {
                    request_id: ocr_request_id,
                    screen_rect,
                    result: res,
                });
                wake_ui(&slot);
            });
            ActionOutcome::None
        }
        SnipCommand::QuickAsk => ActionOutcome::OpenQuickAsk(cropped),
        SnipCommand::Translate | SnipCommand::ExplainCode => ActionOutcome::ProcessCrop {
            crop: cropped,
            action: if command == SnipCommand::ExplainCode {
                SnipAction::ExplainCode
            } else {
                SnipAction::Translate
            },
        },
    }
}
