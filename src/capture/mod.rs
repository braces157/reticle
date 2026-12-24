pub mod screen;

pub use screen::{
    capture_virtual_screen, encode_rgba_to_png, monitor_rects, monitors, visible_windows,
    CroppedImage, MonitorInfo, ScreenRect, VirtualScreenCapture, WindowCandidate, MIN_SNIP_SIZE,
    VISION_EDGE_DEFAULT, VISION_EDGE_OCR, VISION_QUALITY_DEFAULT, VISION_QUALITY_OCR,
};
