use super::{PinRuntimeState, clamp_opacity};
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GWL_EXSTYLE, GetWindowLongW, LWA_ALPHA, SetLayeredWindowAttributes,
    SetWindowLongW, WS_EX_LAYERED,
};
use windows::core::HSTRING;

impl PinRuntimeState {
    pub(super) fn sync_win32_style(&mut self) {
        if !self.placed
            && crate::ui::window::place_window_phys(&self.title, self.initial_phys, true).is_some()
        {
            self.placed = true;
        }
        let needs_dwm = !self.dwm_styled;
        let needs_alpha = (self.opacity - self.applied_opacity).abs() > 0.005;
        if !needs_dwm && !needs_alpha {
            return;
        }
        let wide_title = HSTRING::from(&self.title);
        // SAFETY: Finds our own uniquely titled pin viewport window and sets standard DWM / layered alpha attributes.
        unsafe {
            if let Ok(hwnd) = FindWindowW(None, &wide_title)
                && !hwnd.is_invalid()
            {
                if needs_dwm {
                    // Matches `.pinshot { border-radius: 8px }` in Reticle-Design-Preview.html.
                    let corner = DWMWCP_ROUND;
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_WINDOW_CORNER_PREFERENCE,
                        (&raw const corner).cast(),
                        std::mem::size_of_val(&corner) as u32,
                    );
                    let dark_mode: i32 = 1;
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_USE_IMMERSIVE_DARK_MODE,
                        (&raw const dark_mode).cast(),
                        std::mem::size_of_val(&dark_mode) as u32,
                    );
                    // Neutral dark outer rim matching shared tool window styling (0x00BBGGRR: RGB 36,36,41).
                    let border_color: u32 = 0x00292424;
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_BORDER_COLOR,
                        (&raw const border_color).cast(),
                        std::mem::size_of_val(&border_color) as u32,
                    );
                    self.dwm_styled = true;
                }
                if needs_alpha {
                    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
                    if (ex_style & WS_EX_LAYERED.0 as i32) == 0 {
                        let _ =
                            SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style | WS_EX_LAYERED.0 as i32);
                    }
                    let alpha = (clamp_opacity(self.opacity) * 255.0).round() as u8;
                    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
                    self.applied_opacity = self.opacity;
                }
            }
        }
    }
}
