pub mod screen;

pub use screen::{
    capture_virtual_screen, encode_rgba_to_png, monitor_rects, visible_windows, CroppedImage,
    ScreenRect, VirtualScreenCapture, WindowCandidate, MIN_SNIP_SIZE,
};
