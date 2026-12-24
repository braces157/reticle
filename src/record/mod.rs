pub mod audio;
pub mod capture;
pub mod clock;
pub mod encode;
pub mod gpu;
pub mod hud;
pub mod save;
pub mod session;
pub mod target;
pub mod types;

pub use hud::RecordHudViewport;
pub use save::{
    collect_orphaned_partial_candidates, recover_orphaned_candidates, resolve_recordings_dir,
};
pub use session::RecordController;
pub use types::{
    RecordArtifact, RecordControl, RecordQuality, RecordRequest, RecordSettings, RecordTarget,
    MIN_RECORD_SIZE,
};
