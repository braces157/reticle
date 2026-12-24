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
pub use save::{recover_orphaned_recordings, resolve_recordings_dir};
pub use session::RecordController;
pub use types::{
    RecordArtifact, RecordControl, RecordQuality, RecordRequest, RecordSettings, RecordTarget,
    MIN_RECORD_SIZE,
};
