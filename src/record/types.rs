use crate::capture::ScreenRect;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::time::Duration;

/// Minimum valid recording dimension in physical pixels (H.264 + usability floor).
pub const MIN_RECORD_SIZE: i32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RecordQuality {
    /// Max 1920px long edge, ~6-8 Mbps H.264 + 128 kbps AAC.
    #[default]
    Share,
    /// Native resolution (up to 4K), adaptive bitrate + 160 kbps AAC.
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordSettings {
    pub quality: RecordQuality,
    pub fps: u32,
    pub system_audio: bool,
    pub mic: bool,
    pub countdown_secs: u8,
    pub auto_copy: bool,
    pub capture_cursor: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_dir: Option<String>,
}

impl Default for RecordSettings {
    fn default() -> Self {
        Self {
            quality: RecordQuality::Share,
            fps: 30,
            system_audio: true,
            mic: false,
            countdown_secs: 0,
            auto_copy: true,
            capture_cursor: true,
            save_dir: None,
        }
    }
}

impl RecordSettings {
    pub fn normalize(&mut self) {
        if self.fps != 30 && self.fps != 60 {
            self.fps = 30;
        }
        if self.countdown_secs > 10 {
            self.countdown_secs = 10;
        }
        if self
            .save_dir
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            self.save_dir = None;
        }
    }

    /// Cycles the countdown chip on the top bar: 0s -> 3s -> 5s -> 0s.
    pub fn cycle_countdown(&mut self) {
        self.countdown_secs = match self.countdown_secs {
            0 => 3,
            3 => 5,
            _ => 0,
        };
    }

    pub fn toggle_fps(&mut self) {
        self.fps = if self.fps == 60 { 30 } else { 60 };
    }

    pub fn toggle_quality(&mut self) {
        self.quality = match self.quality {
            RecordQuality::Share => RecordQuality::Full,
            RecordQuality::Full => RecordQuality::Share,
        };
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordTarget {
    Area {
        hmonitor: isize,
        monitor_rect: ScreenRect,
        /// Physical virtual-screen rect clamped to `monitor_rect` with even width/height >= 64.
        crop_phys: ScreenRect,
    },
    Window {
        hwnd: isize,
        title: String,
        initial_rect: ScreenRect,
        monitor_rect: ScreenRect,
    },
    Display {
        hmonitor: isize,
        monitor_rect: ScreenRect,
    },
}

impl RecordTarget {
    /// Physical bounding rect on the virtual desktop (used for HUD placement).
    pub fn bounds_phys(&self) -> ScreenRect {
        match *self {
            Self::Area { crop_phys, .. } => crop_phys,
            Self::Window { initial_rect, .. } => initial_rect,
            Self::Display { monitor_rect, .. } => monitor_rect,
        }
    }

    /// Display monitor rect containing the target (used for HUD clamping).
    pub fn monitor_rect_phys(&self) -> ScreenRect {
        match *self {
            Self::Area { monitor_rect, .. }
            | Self::Window { monitor_rect, .. }
            | Self::Display { monitor_rect, .. } => monitor_rect,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RecordRequest {
    pub target: RecordTarget,
    pub settings: RecordSettings,
}

#[derive(Debug, Clone)]
pub struct VideoThumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct RecordArtifact {
    pub path: PathBuf,
    pub duration: Duration,
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub had_audio: bool,
    pub hardware_transforms_requested: bool,
    pub copied_to_clipboard: bool,
    pub warning: Option<String>,
    pub poster: Option<VideoThumb>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RecordPhase {
    Idle = 0,
    Countdown = 1,
    Starting = 2,
    Recording = 3,
    Paused = 4,
    Finalizing = 5,
}

impl RecordPhase {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Countdown,
            2 => Self::Starting,
            3 => Self::Recording,
            4 => Self::Paused,
            5 => Self::Finalizing,
            _ => Self::Idle,
        }
    }

    pub fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HudSnapshotValues {
    pub phase: RecordPhase,
    pub countdown_remaining_secs: u32,
    pub elapsed_ms: u64,
    pub system_audio_available: bool,
    pub system_audio_muted: bool,
    pub mic_available: bool,
    pub mic_muted: bool,
}

/// Lock-free HUD state shared between the recording worker thread and egui HUD viewport.
pub struct HudSnapshot {
    phase: AtomicU8,
    countdown_remaining_secs: AtomicU32,
    elapsed_ms: AtomicU64,
    system_audio_available: AtomicBool,
    system_audio_muted: AtomicBool,
    mic_available: AtomicBool,
    mic_muted: AtomicBool,
}

impl Default for HudSnapshot {
    fn default() -> Self {
        Self::new()
    }
}

impl HudSnapshot {
    pub fn new() -> Self {
        Self {
            phase: AtomicU8::new(RecordPhase::Idle as u8),
            countdown_remaining_secs: AtomicU32::new(0),
            elapsed_ms: AtomicU64::new(0),
            system_audio_available: AtomicBool::new(false),
            system_audio_muted: AtomicBool::new(false),
            mic_available: AtomicBool::new(false),
            mic_muted: AtomicBool::new(false),
        }
    }

    pub fn reset(&self) {
        self.phase.store(RecordPhase::Idle as u8, Ordering::Release);
        self.countdown_remaining_secs.store(0, Ordering::Release);
        self.elapsed_ms.store(0, Ordering::Release);
        self.system_audio_available.store(false, Ordering::Release);
        self.system_audio_muted.store(false, Ordering::Release);
        self.mic_available.store(false, Ordering::Release);
        self.mic_muted.store(false, Ordering::Release);
    }

    pub fn set_phase(&self, phase: RecordPhase) {
        self.phase.store(phase as u8, Ordering::Release);
    }

    pub fn phase(&self) -> RecordPhase {
        RecordPhase::from_u8(self.phase.load(Ordering::Acquire))
    }

    pub fn set_countdown(&self, secs: u32) {
        self.countdown_remaining_secs.store(secs, Ordering::Release);
    }

    pub fn set_elapsed_ms(&self, ms: u64) {
        self.elapsed_ms.store(ms, Ordering::Release);
    }

    pub fn set_audio_availability(&self, sys_avail: bool, mic_avail: bool) {
        self.system_audio_available.store(sys_avail, Ordering::Release);
        self.mic_available.store(mic_avail, Ordering::Release);
    }

    pub fn set_system_muted(&self, muted: bool) {
        self.system_audio_muted.store(muted, Ordering::Release);
    }

    pub fn set_mic_muted(&self, muted: bool) {
        self.mic_muted.store(muted, Ordering::Release);
    }

    pub fn is_system_muted(&self) -> bool {
        self.system_audio_muted.load(Ordering::Acquire)
    }

    pub fn is_mic_muted(&self) -> bool {
        self.mic_muted.load(Ordering::Acquire)
    }

    pub fn load(&self) -> HudSnapshotValues {
        HudSnapshotValues {
            phase: self.phase(),
            countdown_remaining_secs: self.countdown_remaining_secs.load(Ordering::Acquire),
            elapsed_ms: self.elapsed_ms.load(Ordering::Acquire),
            system_audio_available: self.system_audio_available.load(Ordering::Acquire),
            system_audio_muted: self.system_audio_muted.load(Ordering::Acquire),
            mic_available: self.mic_available.load(Ordering::Acquire),
            mic_muted: self.mic_muted.load(Ordering::Acquire),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordControl {
    TogglePause,
    ToggleSystemMute,
    ToggleMicMute,
    Stop,
    Discard,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_normalize_clamps_invalid_values() {
        let mut s = RecordSettings {
            fps: 144,
            countdown_secs: 99,
            save_dir: Some("   ".to_string()),
            ..Default::default()
        };
        s.normalize();
        assert_eq!(s.fps, 30);
        assert_eq!(s.countdown_secs, 10);
        assert_eq!(s.save_dir, None);
    }

    #[test]
    fn countdown_cycles_zero_three_five() {
        let mut s = RecordSettings::default();
        assert_eq!(s.countdown_secs, 0);
        s.cycle_countdown();
        assert_eq!(s.countdown_secs, 3);
        s.cycle_countdown();
        assert_eq!(s.countdown_secs, 5);
        s.cycle_countdown();
        assert_eq!(s.countdown_secs, 0);
    }
}
