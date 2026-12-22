pub mod actions;
pub mod annotate;
mod icons;
pub mod overlay_ui;
pub mod raster;
pub mod save;
mod spotlight;
pub mod state;
pub mod toolbar;
mod win32;

pub use actions::{ActionOutcome, execute_snip_command};
pub use overlay_ui::{
    SnipOverlayResult, SnipOverlaySession, hide_overlay_viewport, overlay_viewport_id,
    prepare_overlay_window_cloaked,
};
pub use state::{SnipCommand, SnipMode};
