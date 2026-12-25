//! Shows what a scrolling capture is taking: the rest of the screen is dimmed and the selection is
//! outlined, in amber while the capture is paused.
//!
//! The windows lie around the selection and let the pointer and the wheel through. They are also
//! excluded from capture, which is what lets an outline go inside the selection where it reaches
//! the edge of the screen.

use crate::capture::ScreenRect;
use crate::ui::theme;
use egui::Color32;
use std::sync::Once;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, FillRect, HDC, InvalidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetWindowLongPtrW, LWA_ALPHA, RegisterClassW, SW_SHOWNOACTIVATE, SetLayeredWindowAttributes,
    SetWindowDisplayAffinity, SetWindowLongPtrW, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WM_ERASEBKGND,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

/// The rest of the screen is dimmed like the snip overlay's surroundings.
const DIM_COLOR: Color32 = Color32::from_rgb(6, 6, 9);
const DIM_ALPHA: u8 = 143;
const CLASS: PCWSTR = w!("ReticleScrollFrame");

/// Where the windows go.
#[derive(Debug, PartialEq, Eq)]
struct Layout {
    /// Four strips around the selection. `true` marks one that had to go inside it.
    outline: [(ScreenRect, bool); 4],
    /// Up to four rectangles covering the rest of the monitor.
    dim: Vec<ScreenRect>,
}

fn layout(region: ScreenRect, monitor: ScreenRect, edge: i32) -> Layout {
    let region = region.clamp_to(monitor);
    let (left, top) = (region.x, region.y);
    let (right, bottom) = (region.x + region.width, region.y + region.height);
    let (end_x, end_y) = (monitor.x + monitor.width, monitor.y + monitor.height);
    // Whether there is room for the outline outside each side.
    let (out_left, out_top) = (left - monitor.x >= edge, top - monitor.y >= edge);
    let (out_right, out_bottom) = (end_x - right >= edge, end_y - bottom >= edge);
    // The box the outline fills.
    let x0 = if out_left { left - edge } else { left };
    let y0 = if out_top { top - edge } else { top };
    let x1 = if out_right { right + edge } else { right };
    let y1 = if out_bottom { bottom + edge } else { bottom };
    let rect = |x0, y0, x1, y1| ScreenRect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    };
    Layout {
        outline: [
            (rect(x0, y0, x1, y0 + edge), !out_top),
            (rect(x0, y1 - edge, x1, y1), !out_bottom),
            (rect(x0, top, x0 + edge, bottom), !out_left),
            (rect(x1 - edge, top, x1, bottom), !out_right),
        ],
        dim: [
            rect(monitor.x, monitor.y, end_x, y0),
            rect(monitor.x, y1, end_x, end_y),
            rect(monitor.x, y0, x0, y1),
            rect(x1, y0, end_x, y1),
        ]
        .into_iter()
        .filter(|r| r.width > 0 && r.height > 0)
        .collect(),
    }
}

/// The frame on screen. It must be dropped on the thread that showed it, which also has to pump
/// messages for it to repaint.
pub struct RegionFrame {
    outline: Vec<HWND>,
    dim: Vec<HWND>,
    paused: bool,
}

impl RegionFrame {
    /// `edge` is the outline's width in physical pixels.
    pub fn show(region: ScreenRect, monitor: ScreenRect, edge: i32) -> Self {
        let layout = layout(region, monitor, edge.max(1));
        let dim = layout
            .dim
            .into_iter()
            .filter_map(|rect| create(rect, DIM_COLOR, DIM_ALPHA).map(|(window, _)| reveal(window)))
            .collect();
        let outline = layout
            .outline
            .into_iter()
            .filter_map(|(rect, inside)| {
                let (window, excluded) = create(rect, theme::ACCENT_PICK, 255)?;
                if inside && !excluded {
                    // It would be stitched into the capture.
                    destroy(window);
                    return None;
                }
                Some(reveal(window))
            })
            .collect();
        Self {
            outline,
            dim,
            paused: false,
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        let color = colorref(if paused {
            theme::WARN_TEXT
        } else {
            theme::ACCENT_PICK
        });
        for &window in &self.outline {
            // SAFETY: A live window this value created; the color is read back in `frame_proc`.
            unsafe {
                SetWindowLongPtrW(window, GWLP_USERDATA, color.0 as isize);
                let _ = InvalidateRect(Some(window), None, true);
            }
        }
    }
}

impl Drop for RegionFrame {
    fn drop(&mut self) {
        for &window in self.outline.iter().chain(&self.dim) {
            destroy(window);
        }
    }
}

fn colorref(color: Color32) -> COLORREF {
    COLORREF(u32::from_le_bytes([color.r(), color.g(), color.b(), 0]))
}

/// A hidden, click-through window, and whether it could be excluded from capture.
fn create(rect: ScreenRect, color: Color32, alpha: u8) -> Option<(HWND, bool)> {
    static REGISTER: Once = Once::new();
    // SAFETY: Asks for the handle of this executable.
    let instance = HINSTANCE::from(unsafe { GetModuleHandleW(None) }.ok()?);
    REGISTER.call_once(|| {
        let class = WNDCLASSW {
            lpfnWndProc: Some(frame_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        // SAFETY: The class refers only to static data; failure surfaces when creating windows.
        unsafe { RegisterClassW(&class) };
    });
    let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
    // SAFETY: A popup of the class above with no parent, menu or creation data.
    let window = unsafe {
        CreateWindowExW(
            style | WS_EX_NOACTIVATE,
            CLASS,
            None,
            WS_POPUP,
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            None,
            None,
            Some(instance),
            None,
        )
    }
    .inspect_err(|err| log::warn!("Scrolling capture frame is unavailable: {err}"))
    .ok()?;
    // SAFETY: The window was just created by this thread.
    let excluded = unsafe {
        SetWindowLongPtrW(window, GWLP_USERDATA, colorref(color).0 as isize);
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), alpha, LWA_ALPHA);
        SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE).is_ok()
    };
    Some((window, excluded))
}

fn reveal(window: HWND) -> HWND {
    // SAFETY: A live window; showing it must not take the focus from the captured one.
    unsafe {
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
    }
    window
}

fn destroy(window: HWND) {
    // SAFETY: Only called with windows this module created on the current thread.
    unsafe {
        let _ = DestroyWindow(window);
    }
}

/// Fills the window with the color kept in its user data.
unsafe extern "system" fn frame_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_ERASEBKGND {
        // SAFETY: WM_ERASEBKGND passes a device context that is valid for this call, and the brush
        // is owned and released here.
        unsafe {
            let mut rect = RECT::default();
            let _ = GetClientRect(window, &mut rect);
            let color = COLORREF(GetWindowLongPtrW(window, GWLP_USERDATA) as u32);
            let brush = CreateSolidBrush(color);
            FillRect(HDC(wparam.0 as *mut _), &rect, brush);
            let _ = DeleteObject(brush.into());
        }
        return LRESULT(1);
    }
    // SAFETY: Forwards the unchanged message.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: i32, height: i32) -> ScreenRect {
        ScreenRect {
            x,
            y,
            width,
            height,
        }
    }

    fn overlap(a: ScreenRect, b: ScreenRect) -> bool {
        a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
    }

    #[test]
    fn the_frame_surrounds_the_selection_without_covering_it() {
        let monitor = rect(-1920, 0, 1920, 1080);
        let region = rect(-1500, 200, 600, 400);
        let layout = layout(region, monitor, 4);

        let strips: Vec<ScreenRect> = layout.outline.iter().map(|&(strip, _)| strip).collect();
        assert!(layout.outline.iter().all(|&(_, inside)| !inside));
        assert_eq!(layout.dim.len(), 4);
        let all: Vec<ScreenRect> = strips.iter().chain(&layout.dim).copied().collect();
        for (i, &a) in all.iter().enumerate() {
            assert!(!overlap(a, region), "{a:?} covers the selection");
            assert!(
                all[i + 1..].iter().all(|&b| !overlap(a, b)),
                "{a:?} overlaps"
            );
        }
        let area = |r: &ScreenRect| i64::from(r.width) * i64::from(r.height);
        assert_eq!(
            all.iter().map(area).sum::<i64>() + area(&region),
            area(&monitor),
            "nothing is left undimmed"
        );
    }

    #[test]
    fn outline_goes_inside_where_the_selection_reaches_the_screen_edge() {
        let monitor = rect(0, 0, 1920, 1080);
        let layout = layout(monitor, monitor, 4);
        assert!(layout.dim.is_empty());
        for (strip, inside) in layout.outline {
            assert!(inside, "{strip:?}");
            assert_eq!(strip.clamp_to(monitor), strip, "stays on the monitor");
        }
    }
}
