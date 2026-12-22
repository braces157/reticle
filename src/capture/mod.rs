mod screen;
mod win32;

pub use screen::*;
pub use win32::{WindowCandidate, capture_virtual_screen, monitor_rects, visible_windows};
