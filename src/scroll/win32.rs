//! The real [`ScrollSurface`]: GDI grabs of the selection, the two ways of sending it the wheel,
//! and the stop/pause rules.

use super::engine::{Control, ScrollSurface};
use super::stitch::{Frame, Stitcher};
use super::{ScrollStatus, Signal};
use crate::capture::{
    HdrRegionCapture, ScreenRect, blit_screen, capture_virtual_screen, monitor_rects,
    query_monitor_color_infos,
};
use crate::ui::window::work_area_at;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
    VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetClassNameW, GetCursorPos, GetWindowThreadProcessId, PostMessageW,
    SetCursorPos, SetForegroundWindow, WM_MOUSEWHEEL, WindowFromPoint,
};

/// Time for the dismissed overlay to leave the screen before the first grab.
const OVERLAY_GONE: Duration = Duration::from_millis(200);
/// Size of the progress preview, in pixels.
const PREVIEW_WIDTH: usize = 400;
const PREVIEW_HEIGHT: usize = 900;
/// The pointer must rest this long after the user moves it before scrolling resumes.
const POINTER_STILL: Duration = Duration::from_millis(350);
const KEY_POLL: Duration = Duration::from_millis(20);

/// How the wheel reaches the content.
#[derive(Clone, Copy)]
enum Wheel {
    /// Sent straight to the window drawing the selection, which leaves the pointer free.
    Window(HWND),
    /// Real input, which goes to whatever is under the pointer.
    Pointer,
}

pub struct DesktopSurface {
    region: ScreenRect,
    hdr: bool,
    /// Quicker, steadier HDR grabs, when the region lies on one HDR monitor.
    hdr_session: Option<HdrRegionCapture>,
    status: Arc<ScrollStatus>,
    wheel: Wheel,
    /// The point in the selection that the wheel is aimed at.
    aim: POINT,
    /// The top-level window that was there when the capture began.
    target: Option<HWND>,
    home: POINT,
    /// Where this capture put the pointer, if it moved it.
    placed: Option<POINT>,
    last_cursor: POINT,
    user_moved_at: Option<Instant>,
    /// Why scrolling is paused, when it is.
    blocked: Option<&'static str>,
    /// Rows in the image when the preview was last made.
    previewed: usize,
}

impl DesktopSurface {
    pub fn new(region: ScreenRect, status: Arc<ScrollStatus>) -> Result<Self, String> {
        std::thread::sleep(OVERLAY_GONE);
        let home = cursor_pos()?;
        // Above the middle: stitched rows come from lower down, so whatever a pointer resting
        // here makes light up or pop up is not copied into them.
        let aim = POINT {
            x: region.x + region.width / 2,
            y: region.y + region.height / 3,
        };
        focus_window_at(aim);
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
        log::info!(
            "Scrolling capture: HDR {hdr}, persistent session {}",
            hdr_session.is_some()
        );
        let mut surface = Self {
            region,
            hdr,
            hdr_session,
            status,
            wheel: Wheel::Pointer,
            aim,
            target: target_at(aim).map(top_level),
            home,
            placed: None,
            last_cursor: home,
            user_moved_at: None,
            blocked: None,
            previewed: 0,
        };
        match target_at(aim) {
            Some(window) => surface.use_window(window)?,
            None => surface.use_pointer()?,
        }
        Ok(surface)
    }

    fn use_window(&mut self, window: HWND) -> Result<(), String> {
        log::info!(
            "Scrolling capture: messaging a {:?} window",
            class_name(window)
        );
        self.wheel = Wheel::Window(window);
        self.status.set_pointer_needed(false);
        // A pointer left on the selection would be stitched in as hover effects.
        if self.region.contains_point(self.home.x, self.home.y) {
            self.place(out_of_the_way(self.region))?;
        }
        Ok(())
    }

    fn use_pointer(&mut self) -> Result<(), String> {
        log::info!("Scrolling capture: using the pointer and real wheel input");
        self.wheel = Wheel::Pointer;
        self.status.set_pointer_needed(true);
        self.place(self.aim)
    }

    fn place(&mut self, point: POINT) -> Result<(), String> {
        // SAFETY: Moves the pointer to a physical screen point.
        unsafe { SetCursorPos(point.x, point.y) }
            .map_err(|err| format!("could not move the pointer: {err}"))?;
        self.placed = Some(point);
        self.last_cursor = point;
        self.user_moved_at = None;
        Ok(())
    }

    fn poll_escape(&self) {
        if escape_pressed() {
            self.status.finish();
        }
    }

    /// Whether the window at `point` is still the one being captured.
    fn on_target(&self, point: POINT) -> bool {
        self.target
            .is_none_or(|target| target_at(point).map(top_level) == Some(target))
    }

    /// Why scrolling should wait, if it should. Messages only wait while the pointer moves over the
    /// selection, where its hover effects would be stitched in. Real input also needs the pointer
    /// to stay on the selection.
    fn pointer_block(&mut self) -> Option<&'static str> {
        let Ok(now) = cursor_pos() else {
            return None;
        };
        if now != self.last_cursor {
            self.last_cursor = now;
            self.user_moved_at = Some(Instant::now());
        }
        let inside = self.region.contains_point(now.x, now.y);
        let moving = self
            .user_moved_at
            .is_some_and(|at| at.elapsed() < POINTER_STILL);
        match self.wheel {
            Wheel::Window(_) => (inside && moving).then_some("the pointer is moving over it"),
            Wheel::Pointer if !inside => Some("the pointer is outside the selection"),
            Wheel::Pointer if own_window_at(now) => Some("the pointer is over a Reticle window"),
            Wheel::Pointer if !self.on_target(now) => Some("another window is under the pointer"),
            Wheel::Pointer => moving.then_some("the pointer is moving"),
        }
    }
}

impl Drop for DesktopSurface {
    fn drop(&mut self) {
        // Put the pointer back, unless the user has since taken it somewhere else.
        if let Some(placed) = self.placed
            && cursor_pos().is_ok_and(|now| now == placed)
        {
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
        if let Wheel::Window(window) = self.wheel {
            match post_wheel(window, self.aim, delta) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    // Windows refuses messages to apps running as administrator, among others.
                    log::warn!("Scrolling capture could not message the window: {err}");
                    self.use_pointer()?;
                    // The window may have closed; `control` pauses until it is back.
                    if !self.on_target(self.aim) {
                        return Ok(());
                    }
                }
            }
        }
        send_wheel(delta)
    }

    fn scale(&self) -> f32 {
        let centre = POINT {
            x: self.region.x + self.region.width / 2,
            y: self.region.y + self.region.height / 2,
        };
        work_area_at(centre).map_or(1.0, |(_, scale)| scale)
    }

    fn switch_method(&mut self) -> bool {
        matches!(self.wheel, Wheel::Window(_)) && self.use_pointer().is_ok()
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
            Signal::Run => {
                let blocked = self.pointer_block();
                if blocked != self.blocked {
                    self.blocked = blocked;
                    match blocked {
                        Some(why) => log::info!("Scrolling paused: {why}"),
                        None => log::info!("Scrolling resumed"),
                    }
                }
                if blocked.is_some() {
                    Control::Paused
                } else {
                    Control::Run
                }
            }
        }
    }

    fn progress(&mut self, stitcher: &Stitcher, paused: bool) {
        let rows = stitcher.rows();
        self.status.report(rows, paused);
        if rows != self.previewed {
            self.previewed = rows;
            self.status
                .set_preview(stitcher.preview(PREVIEW_WIDTH, PREVIEW_HEIGHT));
        }
    }
}

/// Posts the wheel to `window` as if the pointer were at `at`.
fn post_wheel(window: HWND, at: POINT, delta: i32) -> windows::core::Result<()> {
    // A positive wheel value scrolls up, so moving down the page is negative.
    let wheel = WPARAM(usize::from((-delta) as i16 as u16) << 16);
    let point = LPARAM((u32::from(at.y as u16) << 16 | u32::from(at.x as u16)) as isize);
    // SAFETY: A posted message carrying only values; a stale handle just fails.
    unsafe { PostMessageW(Some(window), WM_MOUSEWHEEL, wheel, point) }
}

fn send_wheel(delta: i32) -> Result<(), String> {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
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

/// A point beside `region` if there is screen there, else on its top edge.
fn out_of_the_way(region: ScreenRect) -> POINT {
    const CLEAR: i32 = 12;
    let (middle_x, middle_y) = (region.x + region.width / 2, region.y + region.height / 3);
    let screens = monitor_rects();
    [
        (region.x - CLEAR, middle_y),
        (region.right() + CLEAR, middle_y),
        (middle_x, region.bottom() + CLEAR),
        (middle_x, region.y - CLEAR),
    ]
    .into_iter()
    .find(|&(x, y)| screens.iter().any(|screen| screen.contains_point(x, y)))
    .map_or(
        POINT {
            x: middle_x,
            y: region.y + 1,
        },
        |(x, y)| POINT { x, y },
    )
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

fn owned_by_us(window: HWND) -> bool {
    let mut pid = 0;
    // SAFETY: Read-only queries; an invalid handle leaves `pid` at zero.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
        pid == GetCurrentProcessId()
    }
}

fn top_level(window: HWND) -> HWND {
    // SAFETY: Read-only window lookup; a stale handle gives a null one.
    unsafe { GetAncestor(window, GA_ROOT) }
}

/// The innermost window drawing `point`, unless it is one of Reticle's.
fn target_at(point: POINT) -> Option<HWND> {
    // SAFETY: Read-only window lookup.
    let window = unsafe { WindowFromPoint(point) };
    (!window.is_invalid() && !owned_by_us(window)).then_some(window)
}

/// Names the kind of window for the log, which says more than a handle and nothing private.
fn class_name(window: HWND) -> String {
    let mut name = [0u16; 128];
    // SAFETY: `name` is writable storage for the class name.
    let len = unsafe { GetClassNameW(window, &mut name) } as usize;
    String::from_utf16_lossy(&name[..len])
}

fn own_window_at(point: POINT) -> bool {
    // SAFETY: Read-only window lookup.
    let window = unsafe { WindowFromPoint(point) };
    !window.is_invalid() && owned_by_us(window)
}

/// Windows can be set to send the wheel to the focused window instead of the hovered one.
fn focus_window_at(point: POINT) {
    if let Some(window) = target_at(point) {
        // SAFETY: A valid window from the lookup above; failure is harmless.
        unsafe {
            let _ = SetForegroundWindow(top_level(window));
        }
    }
}
