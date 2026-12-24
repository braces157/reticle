mod screen;
mod win32;

pub use screen::*;
pub use win32::{
    MonitorInfo, WindowCandidate, capture_virtual_screen, monitor_rects, monitors, visible_windows,
};
