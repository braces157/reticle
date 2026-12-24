//! The real [`ScrollSurface`]: GDI grabs of the selection, wheel input to whatever is under the
//! pointer, and the stop/pause rules.

use super::engine::{Control, ScrollSurface};
use super::stitch::Frame;
use super::{ScrollStatus, Signal};
use crate::capture::{
    HdrRegionCapture, ScreenRect, blit_screen, capture_virtual_screen, query_monitor_color_infos,
};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
    VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetCursorPos, GetWindowThreadProcessId, SetCursorPos,
    SetForegroundWindow, WindowFromPoint,
};

/// Time for the dismissed overlay to leave the screen before the first grab.
const OVERLAY_GONE: Duration = Duration::from_millis(200);
/// The pointer must rest this long after the user moves it before scrolling resumes.
const POINTER_STILL: Duration = Duration::from_millis(350);
const KEY_POLL: Duration = Duration::from_millis(20);

pub struct DesktopSurface {
    region: ScreenRect,
    hdr: bool,
    /// Quicker, steadier HDR grabs, when the region lies on one HDR monitor.
    hdr_session: Option<HdrRegionCapture>,
    status: Arc<ScrollStatus>,
    home: POINT,
    parked: POINT,
    last_cursor: POINT,
    user_moved_at: Option<Instant>,
}

impl DesktopSurface {
    pub fn new(region: ScreenRect, status: Arc<ScrollStatus>) -> Result<Self, String> {
        std::thread::sleep(OVERLAY_GONE);
        let home = cursor_pos()?;
        // Above the middle: stitched rows come from lower down, so whatever the pointer makes
        // light up or pop up there is not copied into them.
        let parked = POINT {
            x: region.x + region.width / 2,
            y: region.y + region.height / 3,
        };
        focus_window_at(parked);
        // SAFETY: Moves the pointer to a physical screen point inside the selection.
        unsafe { SetCursorPos(parked.x, parked.y) }
            .map_err(|err| format!("could not move the pointer: {err}"))?;
        // Discard an Escape pressed before this capture began.
        escape_pressed();
        let hdr = query_monitor_color_infos().iter().any(|monitor| {
            let overlap = region.clamp_to(monitor.rect);
            monitor.is_hdr && overlap.width > 0 && overlap.height > 0
        });
        let hdr_session = if hdr {
            HdrRegionCapture::start(region).unwrap_or_else(|err| {
                log::warn!("Scrolling capture is using the slower HDR path: {err}");
                None
            })
        } else {
            None
        };
        Ok(Self {
            region,
            hdr,
            hdr_session,
            status,
            home,
            parked,
            last_cursor: parked,
            user_moved_at: None,
        })
    }

    fn poll_escape(&self) {
        if escape_pressed() {
            self.status.finish();
        }
    }

    /// The wheel goes to whatever is under the pointer, so scrolling waits while the pointer is
    /// outside the selection, over one of Reticle's own windows, or still being moved.
    fn pointer_blocks(&mut self) -> bool {
        let Ok(now) = cursor_pos() else {
            return false;
        };
        if now != self.last_cursor {
            self.last_cursor = now;
            if now != self.parked {
                self.user_moved_at = Some(Instant::now());
            }
        }
        !self.region.contains_point(now.x, now.y)
            || own_window_at(now)
            || self
                .user_moved_at
                .is_some_and(|at| at.elapsed() < POINTER_STILL)
    }
}

impl Drop for DesktopSurface {
    fn drop(&mut self) {
        // Put the pointer back, unless the user has since taken it somewhere else.
        if cursor_pos().is_ok_and(|now| now == self.parked) {
            // SAFETY: Restores the position read from the same desktop before capture.
            unsafe {
                let _ = SetCursorPos(self.home.x, self.home.y);
            }
        }
    }
}

impl ScrollSurface for DesktopSurface {
    /// BGRA, as GDI delivers it: settling only compares grabs, so converting can wait.
    fn grab(&mut self) -> Result<Frame, String> {
        let ScreenRect {
            x,
            y,
            width,
            height,
        } = self.region;
        Ok(Frame {
            width: width as usize,
            height: height as usize,
            pixels: blit_screen(x, y, width, height).map_err(|err| err.to_string())?,
        })
    }

    fn grab_final(&mut self, settled: &Frame) -> Result<Frame, String> {
        if let Some(session) = &mut self.hdr_session {
            match session.grab() {
                Ok(pixels) => {
                    return Ok(Frame {
                        width: settled.width,
                        height: settled.height,
                        pixels,
                    });
                }
                Err(err) => {
                    log::warn!("Scrolling capture is using the slower HDR path: {err}");
                    self.hdr_session = None;
                }
            }
        }
        if self.hdr {
            // Only the full-desktop path tone maps HDR monitors.
            let cropped = capture_virtual_screen()
                .and_then(|desktop| desktop.crop_to_rgba(self.region))
                .map_err(|err| err.to_string())?;
            return Ok(Frame {
                width: cropped.width as usize,
                height: cropped.height as usize,
                pixels: cropped.rgba,
            });
        }
        let mut view = settled.clone();
        for pixel in view.pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        Ok(view)
    }

    fn scroll(&mut self, delta: i32) -> Result<(), String> {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    // A positive wheel value scrolls up, so moving down the page is negative.
                    mouseData: (-delta) as u32,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    ..Default::default()
                },
            },
        };
        // SAFETY: One fully initialized INPUT record of the size passed.
        let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
        if sent == 1 {
            Ok(())
        } else {
            Err("Windows blocked the scroll input".to_string())
        }
    }

    fn sleep(&mut self, duration: Duration) {
        // Short slices so a quick Escape tap is not missed.
        let until = Instant::now() + duration;
        loop {
            self.poll_escape();
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(KEY_POLL));
        }
    }

    fn control(&mut self) -> Control {
        self.poll_escape();
        match self.status.signal() {
            Signal::Cancel => Control::Cancel,
            Signal::Finish => Control::Finish,
            Signal::Run if self.pointer_blocks() => Control::Paused,
            Signal::Run => Control::Run,
        }
    }

    fn progress(&mut self, rows: usize, paused: bool) {
        self.status.report(rows, paused);
    }
}

fn cursor_pos() -> Result<POINT, String> {
    let mut point = POINT::default();
    // SAFETY: GetCursorPos writes only to the local POINT.
    unsafe { GetCursorPos(&mut point) }
        .map(|()| point)
        .map_err(|err| format!("could not read the pointer: {err}"))
}

fn escape_pressed() -> bool {
    // SAFETY: Read-only key state query. The high bit means held, the low bit "pressed since".
    let state = unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) } as u16;
    state & 0x8001 != 0
}

/// The top-level window under `point` and the process that owns it.
fn window_at(point: POINT) -> Option<(HWND, u32)> {
    // SAFETY: Read-only window lookups; the handle is checked before use.
    unsafe {
        let hit = WindowFromPoint(point);
        if hit.is_invalid() {
            return None;
        }
        let root = GetAncestor(hit, GA_ROOT);
        let mut pid = 0;
        GetWindowThreadProcessId(root, Some(&mut pid));
        Some((root, pid))
    }
}

fn own_window_at(point: POINT) -> bool {
    // SAFETY: GetCurrentProcessId has no preconditions.
    window_at(point).is_some_and(|(_, pid)| pid == unsafe { GetCurrentProcessId() })
}

/// Windows can be set to send the wheel to the focused window instead of the hovered one.
fn focus_window_at(point: POINT) {
    if !own_window_at(point)
        && let Some((window, _)) = window_at(point)
    {
        // SAFETY: A valid top-level window from the lookup above; failure is harmless.
        unsafe {
            let _ = SetForegroundWindow(window);
        }
    }
}
