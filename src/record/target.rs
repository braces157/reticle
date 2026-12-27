use crate::capture::{MonitorInfo, ScreenRect};
use crate::record::types::{MIN_RECORD_SIZE, RecordQuality, RecordTarget};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindow, IsWindowVisible};

/// Runtime health of a captured top-level window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowHealth {
    Active,
    Minimized,
    Closed,
}

/// Clamps width/height to at least `MIN_RECORD_SIZE` and floors each dimension to an even integer.
pub fn normalize_even_size(w: i32, h: i32) -> (u32, u32) {
    let nw = (w.max(MIN_RECORD_SIZE) as u32) & !1;
    let nh = (h.max(MIN_RECORD_SIZE) as u32) & !1;
    (nw, nh)
}

/// Clamps `rect` to `monitor_rect`, floors width and height to even pixels, and rejects
/// regions smaller than `MIN_RECORD_SIZE` on either axis.
pub fn clamp_area_to_monitor(rect: ScreenRect, monitor_rect: ScreenRect) -> Option<ScreenRect> {
    let clamped = rect.clamp_to(monitor_rect);
    let width = clamped.width & !1;
    let height = clamped.height & !1;
    if width < MIN_RECORD_SIZE || height < MIN_RECORD_SIZE {
        return None;
    }
    Some(ScreenRect {
        x: clamped.x,
        y: clamped.y,
        width,
        height,
    })
}

fn rect_contains_i64(rect: ScreenRect, px: i64, py: i64) -> bool {
    let left = rect.x as i64;
    let top = rect.y as i64;
    let right = left + rect.width as i64;
    let bottom = top + rect.height as i64;
    px >= left && px < right && py >= top && py < bottom
}

fn overlap_area_i64(a: ScreenRect, b: ScreenRect) -> i64 {
    let left = (a.x as i64).max(b.x as i64);
    let top = (a.y as i64).max(b.y as i64);
    let right = (a.x as i64 + a.width as i64).min(b.x as i64 + b.width as i64);
    let bottom = (a.y as i64 + a.height as i64).min(b.y as i64 + b.height as i64);
    (right - left).max(0) * (bottom - top).max(0)
}

/// Resolves an arbitrary virtual-screen area selection to the monitor containing its center
/// (or the monitor with the largest overlap area), clamped to that monitor with even bounds.
pub fn resolve_area_target(rect: ScreenRect, monitors: &[MonitorInfo]) -> Option<RecordTarget> {
    if monitors.is_empty() || rect.width <= 0 || rect.height <= 0 {
        return None;
    }

    let center_x = rect.x as i64 + (rect.width as i64) / 2;
    let center_y = rect.y as i64 + (rect.height as i64) / 2;

    let monitor = monitors
        .iter()
        .find(|m| rect_contains_i64(m.rect, center_x, center_y))
        .copied()
        .or_else(|| {
            monitors
                .iter()
                .map(|m| (*m, overlap_area_i64(rect, m.rect)))
                .filter(|(_, area)| *area > 0)
                .max_by_key(|(_, area)| *area)
                .map(|(m, _)| m)
        })?;

    let crop_phys = clamp_area_to_monitor(rect, monitor.rect)?;
    Some(RecordTarget::Area {
        hmonitor: monitor.hmonitor,
        monitor_rect: monitor.rect,
        crop_phys,
    })
}

/// Computes encoder output dimensions for a source size and quality preset.
///
/// Caps the long edge at 1920 (`Share`) or 3840 (`Full`), never upscales, preserves aspect ratio,
/// and floors both edges to even values at or above `MIN_RECORD_SIZE`.
pub fn compute_output_dimensions(src_w: u32, src_h: u32, quality: RecordQuality) -> (u32, u32) {
    let max_edge = match quality {
        RecordQuality::Share => 1920u32,
        RecordQuality::Full => 3840u32,
    };

    let sw = src_w.max(1);
    let sh = src_h.max(1);
    let long = sw.max(sh);

    let (raw_w, raw_h) = if long > max_edge {
        let scale = max_edge as f64 / long as f64;
        (
            (sw as f64 * scale).round() as u32,
            (sh as f64 * scale).round() as u32,
        )
    } else {
        (sw, sh)
    };

    normalize_even_size(raw_w as i32, raw_h as i32)
}

/// Computes target H.264 average video bitrate in bits per second.
///
/// - `Share`: proportional to pixels × fps targeting ~6 Mbps at 1080p30, clamped to 2–10 Mbps.
/// - `Full`: `width * height * fps * 0.12`, clamped to 8–40 Mbps.
pub fn compute_video_bitrate(width: u32, height: u32, fps: u32, quality: RecordQuality) -> u32 {
    let px_per_sec = (width as f64) * (height as f64) * (fps.max(1) as f64);
    match quality {
        RecordQuality::Share => {
            const REF_PX_PER_SEC: f64 = 1920.0 * 1080.0 * 30.0;
            let raw = 6_000_000.0 * (px_per_sec / REF_PX_PER_SEC);
            raw.clamp(2_000_000.0, 10_000_000.0).round() as u32
        }
        RecordQuality::Full => {
            let raw = px_per_sec * 0.12;
            raw.clamp(8_000_000.0, 40_000_000.0).round() as u32
        }
    }
}

/// Queries Win32 window state for an active window capture target.
pub fn is_window_still_valid(hwnd: isize) -> WindowHealth {
    if hwnd == 0 {
        return WindowHealth::Closed;
    }
    let handle = HWND(hwnd as *mut std::ffi::c_void);
    // SAFETY: Read-only Win32 window handle validation queries; invalid handles safely return FALSE.
    unsafe {
        if !IsWindow(Some(handle)).as_bool() {
            return WindowHealth::Closed;
        }
        if IsIconic(handle).as_bool() {
            return WindowHealth::Minimized;
        }
        if !IsWindowVisible(handle).as_bool() {
            return WindowHealth::Closed;
        }
    }
    WindowHealth::Active
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(hmonitor: isize, x: i32, y: i32, width: i32, height: i32) -> MonitorInfo {
        MonitorInfo {
            hmonitor,
            rect: ScreenRect {
                x,
                y,
                width,
                height,
            },
            dpi: 96,
        }
    }

    #[test]
    fn normalize_even_size_clamps_and_floors_to_even() {
        assert_eq!(normalize_even_size(0, -10), (64, 64));
        assert_eq!(normalize_even_size(63, 65), (64, 64));
        assert_eq!(normalize_even_size(1919, 1079), (1918, 1078));
        assert_eq!(normalize_even_size(1920, 1080), (1920, 1080));
    }

    #[test]
    fn clamp_area_to_monitor_enforces_bounds_even_and_min_size() {
        let m = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let clamped = clamp_area_to_monitor(
            ScreenRect {
                x: -10,
                y: 5,
                width: 211,
                height: 101,
            },
            m,
        )
        .expect("clamped area should be valid");
        assert_eq!(
            clamped,
            ScreenRect {
                x: 0,
                y: 5,
                width: 200,
                height: 100,
            }
        );

        assert_eq!(
            clamp_area_to_monitor(
                ScreenRect {
                    x: 10,
                    y: 10,
                    width: 63,
                    height: 100,
                },
                m,
            ),
            None
        );

        assert_eq!(
            clamp_area_to_monitor(
                ScreenRect {
                    x: 2000,
                    y: 0,
                    width: 200,
                    height: 200,
                },
                m,
            ),
            None
        );
    }

    #[test]
    fn resolve_area_target_prefers_center_monitor_then_largest_overlap() {
        let monitors = [mon(1, 0, 0, 1920, 1080), mon(2, 1920, 0, 2560, 1440)];

        // Center lies on monitor 2.
        let cross = ScreenRect {
            x: 1820,
            y: 100,
            width: 400,
            height: 300,
        };
        assert_eq!(
            resolve_area_target(cross, &monitors),
            Some(RecordTarget::Area {
                hmonitor: 2,
                monitor_rect: monitors[1].rect,
                crop_phys: ScreenRect {
                    x: 1920,
                    y: 100,
                    width: 300,
                    height: 300,
                },
            })
        );

        // Center lies in a gap above monitor 1/2 -> falls back to largest overlap (monitor 1).
        let gap_monitors = [mon(1, 0, 0, 1000, 1000), mon(2, 1000, 400, 1000, 600)];
        let spanning = ScreenRect {
            x: 700,
            y: -400,
            width: 800,
            height: 1000,
        };
        assert_eq!(
            resolve_area_target(spanning, &gap_monitors),
            Some(RecordTarget::Area {
                hmonitor: 1,
                monitor_rect: gap_monitors[0].rect,
                crop_phys: ScreenRect {
                    x: 700,
                    y: 0,
                    width: 300,
                    height: 600,
                },
            })
        );

        // Completely off-screen returns None.
        assert_eq!(
            resolve_area_target(
                ScreenRect {
                    x: -500,
                    y: -500,
                    width: 200,
                    height: 200,
                },
                &monitors
            ),
            None
        );
        assert_eq!(resolve_area_target(cross, &[]), None);
    }

    #[test]
    fn compute_output_dimensions_scales_caps_and_never_upscales() {
        assert_eq!(
            compute_output_dimensions(1280, 720, RecordQuality::Share),
            (1280, 720)
        );
        assert_eq!(
            compute_output_dimensions(2560, 1440, RecordQuality::Share),
            (1920, 1080)
        );
        assert_eq!(
            compute_output_dimensions(1080, 2400, RecordQuality::Share),
            (864, 1920)
        );
        assert_eq!(
            compute_output_dimensions(2560, 1440, RecordQuality::Full),
            (2560, 1440)
        );
        assert_eq!(
            compute_output_dimensions(5120, 2880, RecordQuality::Full),
            (3840, 2160)
        );
        assert_eq!(
            compute_output_dimensions(1921, 1081, RecordQuality::Share),
            (1920, 1080)
        );
        assert_eq!(
            compute_output_dimensions(10, 10, RecordQuality::Share),
            (64, 64)
        );
        assert_eq!(
            compute_output_dimensions(2560, 80, RecordQuality::Share),
            (1920, 64)
        );
    }

    #[test]
    fn compute_video_bitrate_targets_and_clamps() {
        assert_eq!(
            compute_video_bitrate(1920, 1080, 30, RecordQuality::Share),
            6_000_000
        );
        assert_eq!(
            compute_video_bitrate(1920, 1080, 60, RecordQuality::Share),
            10_000_000
        );
        assert_eq!(
            compute_video_bitrate(320, 240, 30, RecordQuality::Share),
            2_000_000
        );
        assert_eq!(
            compute_video_bitrate(1920, 1080, 30, RecordQuality::Full),
            8_000_000
        );
        assert_eq!(
            compute_video_bitrate(2560, 1440, 60, RecordQuality::Full),
            26_542_080
        );
        assert_eq!(
            compute_video_bitrate(3840, 2160, 60, RecordQuality::Full),
            40_000_000
        );
    }

    #[test]
    fn null_hwnd_reports_closed() {
        assert_eq!(is_window_still_valid(0), WindowHealth::Closed);
    }
}
