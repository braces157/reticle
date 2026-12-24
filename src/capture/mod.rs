pub mod hdr;
mod screen;
mod win32;

pub use hdr::{
    HdrRegionCapture, HdrTonemapParams, MonitorColorInfo, monitor_handle_for_window,
    query_monitor_color_infos,
};
pub use screen::*;
pub use win32::{
    MonitorInfo, WindowCandidate, blit_screen, capture_virtual_screen, monitor_rects, monitors,
    visible_windows,
};
