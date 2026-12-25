//! Scrolling ("infinite") screenshots: scroll the content under a selection, stitch what comes
//! into view, and stop at the end of the content or when the user says so.

mod engine;
mod frame;
mod hud;
mod pace;
mod stitch;
mod win32;

pub use engine::EndReason;
pub use hud::ScrollHud;

use crate::capture::{CroppedImage, ScreenRect};
use crate::ui::{UiEvent, UiSender};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use stitch::Frame;

/// Smallest selection with enough rows left over to line consecutive views up.
pub const MIN_SCROLL_WIDTH: i32 = 40;
pub const MIN_SCROLL_HEIGHT: i32 = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollRequest {
    pub region: ScreenRect,
    pub monitor: ScreenRect,
}

#[derive(Debug)]
pub enum ScrollOutcome {
    Captured {
        image: Arc<CroppedImage>,
        reason: EndReason,
    },
    Cancelled,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Run,
    Finish,
    Cancel,
}

/// Shared between the UI thread, the HUD and the capture worker.
#[derive(Default)]
pub struct ScrollStatus {
    signal: AtomicU8,
    rows: AtomicUsize,
    paused: AtomicBool,
    /// Whether the app being captured only takes the wheel from the pointer.
    pointer_needed: AtomicBool,
    /// The latest preview of the image and its version number.
    preview: Mutex<(u64, Option<Arc<Frame>>)>,
}

impl ScrollStatus {
    /// Stops and keeps the capture. Never overrides a cancel.
    pub fn finish(&self) {
        let _ = self.signal.compare_exchange(
            Signal::Run as u8,
            Signal::Finish as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub fn cancel(&self) {
        self.signal.store(Signal::Cancel as u8, Ordering::Release);
    }

    pub fn signal(&self) -> Signal {
        match self.signal.load(Ordering::Acquire) {
            0 => Signal::Run,
            1 => Signal::Finish,
            _ => Signal::Cancel,
        }
    }

    fn report(&self, rows: usize, paused: bool) {
        self.rows.store(rows, Ordering::Relaxed);
        self.paused.store(paused, Ordering::Relaxed);
    }

    /// `(rows captured so far, paused)`.
    pub fn progress(&self) -> (usize, bool) {
        (
            self.rows.load(Ordering::Relaxed),
            self.paused.load(Ordering::Relaxed),
        )
    }

    fn set_pointer_needed(&self, needed: bool) {
        self.pointer_needed.store(needed, Ordering::Relaxed);
    }

    fn pointer_needed(&self) -> bool {
        self.pointer_needed.load(Ordering::Relaxed)
    }

    fn set_preview(&self, frame: Frame) {
        let mut slot = self.preview.lock().unwrap_or_else(|err| err.into_inner());
        *slot = (slot.0 + 1, Some(Arc::new(frame)));
    }

    /// The preview and its version, if it is newer than version `seen`.
    fn preview_after(&self, seen: u64) -> Option<(u64, Arc<Frame>)> {
        let slot = self.preview.lock().unwrap_or_else(|err| err.into_inner());
        let frame = slot.1.as_ref().filter(|_| slot.0 > seen)?;
        Some((slot.0, Arc::clone(frame)))
    }
}

/// Delivers exactly one outcome, even if the worker unwinds.
struct Reporter(Option<UiSender>);

impl Reporter {
    fn send(mut self, outcome: ScrollOutcome) {
        if let Some(ui) = self.0.take() {
            ui.send(UiEvent::ScrollCaptureFinished(outcome));
        }
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        if let Some(ui) = self.0.take() {
            ui.send(UiEvent::ScrollCaptureFinished(ScrollOutcome::Failed(
                "The capture stopped unexpectedly.".to_string(),
            )));
        }
    }
}

fn capture(request: ScrollRequest, status: Arc<ScrollStatus>) -> ScrollOutcome {
    let result = win32::DesktopSurface::new(request.region, status)
        .and_then(|mut surface| engine::run(&mut surface, engine::MAX_PIXELS));
    match result {
        Ok(Some(captured)) => ScrollOutcome::Captured {
            image: Arc::new(CroppedImage {
                width: captured.width as u32,
                height: captured.height as u32,
                rgba: captured.rgba,
                screen_rect: request.region,
            }),
            reason: captured.reason,
        },
        Ok(None) => ScrollOutcome::Cancelled,
        Err(message) => ScrollOutcome::Failed(message),
    }
}

/// Owns the one capture that may run at a time.
#[derive(Default)]
pub struct ScrollController {
    active: Option<Arc<ScrollStatus>>,
    worker: Option<JoinHandle<()>>,
}

impl ScrollController {
    pub(crate) fn start(
        &mut self,
        request: ScrollRequest,
        ui: UiSender,
    ) -> Result<Arc<ScrollStatus>, String> {
        let status = Arc::new(ScrollStatus::default());
        let worker_status = Arc::clone(&status);
        let reporter = Reporter(Some(ui));
        let worker = std::thread::Builder::new()
            .name("scroll-capture".to_string())
            .spawn(move || reporter.send(capture(request, worker_status)))
            .map_err(|err| format!("could not start the capture thread: {err}"))?;
        self.worker = Some(worker);
        self.active = Some(Arc::clone(&status));
        Ok(status)
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn finish(&self) {
        if let Some(status) = &self.active {
            status.finish();
        }
    }

    pub fn cancel(&self) {
        if let Some(status) = &self.active {
            status.cancel();
        }
    }

    /// Whether the user has discarded the capture, even if it has since finished.
    pub fn cancel_requested(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|status| status.signal() == Signal::Cancel)
    }

    /// Call once the outcome has arrived.
    pub fn clear(&mut self) {
        self.active = None;
    }

    /// Gives a stopped capture a moment to put the pointer back before the process exits.
    pub fn wait(&mut self, limit: Duration) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        let until = Instant::now() + limit;
        while !worker.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
