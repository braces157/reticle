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

pub use actions::{execute_snip_command, ActionOutcome};
pub use overlay_ui::{
    hide_overlay_viewport, overlay_viewport_id, prepare_overlay_window_cloaked, SnipOverlayResult,
    SnipOverlaySession,
};
pub use state::{SnipCommand, SnipMode};
