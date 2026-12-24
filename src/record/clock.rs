use std::sync::atomic::{AtomicI64, Ordering};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

const HNS_PER_SECOND: u128 = 10_000_000;

/// Pure, deterministic timeline tracking active (non-paused) 100-ns ticks.
pub struct ActiveTimeline {
    freq: u64,
    start_tick: i64,
    paused_at_tick: Option<i64>,
    accumulated_paused_ticks: i128,
    last_elapsed_hns: AtomicI64,
}

impl ActiveTimeline {
    pub fn new(freq: i64, start_tick: i64) -> Self {
        Self {
            freq: freq.max(1) as u64,
            start_tick,
            paused_at_tick: None,
            accumulated_paused_ticks: 0,
            last_elapsed_hns: AtomicI64::new(0),
        }
    }

    pub fn pause_at(&mut self, now_tick: i64) {
        if self.paused_at_tick.is_none() {
            self.paused_at_tick = Some(now_tick);
        }
    }

    pub fn resume_at(&mut self, now_tick: i64) {
        if let Some(paused_at) = self.paused_at_tick.take() {
            let delta = (now_tick as i128 - paused_at as i128).max(0);
            self.accumulated_paused_ticks = self.accumulated_paused_ticks.saturating_add(delta);
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused_at_tick.is_some()
    }

    pub fn elapsed_hns_at(&self, now_tick: i64) -> i64 {
        let effective_now = self.paused_at_tick.unwrap_or(now_tick);
        let active_ticks = (effective_now as i128
            - self.start_tick as i128
            - self.accumulated_paused_ticks)
            .max(0) as u128;
        let hns = (active_ticks.saturating_mul(HNS_PER_SECOND) / self.freq as u128)
            .min(i64::MAX as u128) as i64;
        let prev = self.last_elapsed_hns.fetch_max(hns, Ordering::AcqRel);
        prev.max(hns)
    }
}

fn qpc_frequency() -> i64 {
    let mut freq = 0i64;
    // SAFETY: `freq` is a valid stack-allocated `i64` out-parameter; QPC is always supported on Windows.
    let _ = unsafe { QueryPerformanceFrequency(&mut freq) };
    freq.max(1)
}

fn qpc_now() -> i64 {
    let mut counter = 0i64;
    // SAFETY: `counter` is a valid stack-allocated `i64` out-parameter; QPC is always supported on Windows.
    let _ = unsafe { QueryPerformanceCounter(&mut counter) };
    counter
}

/// Win32 QPC-backed active recording clock excluding paused spans.
pub struct ActiveClock {
    timeline: ActiveTimeline,
}

impl Default for ActiveClock {
    fn default() -> Self {
        Self::new()
    }
}

impl ActiveClock {
    pub fn new() -> Self {
        Self {
            timeline: ActiveTimeline::new(qpc_frequency(), qpc_now()),
        }
    }

    pub fn pause(&mut self) {
        self.timeline.pause_at(qpc_now());
    }

    pub fn resume(&mut self) {
        self.timeline.resume_at(qpc_now());
    }

    pub fn is_paused(&self) -> bool {
        self.timeline.is_paused()
    }

    /// Elapsed active time in 100-ns ticks (Media Foundation units), strictly monotonic.
    pub fn elapsed_hns(&self) -> i64 {
        self.timeline.elapsed_hns_at(qpc_now())
    }

    /// Elapsed active time in whole milliseconds.
    pub fn elapsed_ms(&self) -> u64 {
        (self.elapsed_hns().max(0) as u64) / 10_000
    }

    #[cfg(test)]
    pub fn video_frame_timestamp_hns(frame_index: u64, fps: u32) -> i64 {
        ((frame_index as u128 * HNS_PER_SECOND) / fps.max(1) as u128) as i64
    }

    pub fn video_frame_duration_hns(fps: u32) -> i64 {
        (HNS_PER_SECOND / fps.max(1) as u128) as i64
    }

    pub fn audio_sample_timestamp_hns(sample_frames: u64, sample_rate: u32) -> i64 {
        ((sample_frames as u128 * HNS_PER_SECOND) / sample_rate.max(1) as u128) as i64
    }

    pub fn audio_sample_duration_hns(sample_frames: u64, sample_rate: u32) -> i64 {
        ((sample_frames as u128 * HNS_PER_SECOND) / sample_rate.max(1) as u128) as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_excludes_multiple_pause_cycles() {
        // 1 tick = 1 ms (freq = 1000 Hz)
        let mut tl = ActiveTimeline::new(1_000, 100);
        assert!(!tl.is_paused());
        assert_eq!(tl.elapsed_hns_at(600), 500 * 10_000);

        tl.pause_at(1_100); // 1000 ms active
        assert!(tl.is_paused());
        assert_eq!(tl.elapsed_hns_at(5_100), 1_000 * 10_000);

        tl.resume_at(5_100); // paused 4000 ms
        assert!(!tl.is_paused());
        assert_eq!(tl.elapsed_hns_at(5_100), 1_000 * 10_000);
        assert_eq!(tl.elapsed_hns_at(5_600), 1_500 * 10_000);

        tl.pause_at(6_100); // 2000 ms active
        tl.resume_at(8_100); // paused 2000 ms
        assert_eq!(tl.elapsed_hns_at(9_100), 3_000 * 10_000);
    }

    #[test]
    fn timeline_double_pause_and_double_resume_are_idempotent() {
        let mut tl = ActiveTimeline::new(1_000, 0);
        tl.resume_at(100); // no-op when not paused
        assert!(!tl.is_paused());
        assert_eq!(tl.elapsed_hns_at(100), 100 * 10_000);

        tl.pause_at(500);
        tl.pause_at(900); // must keep original pause tick (500)
        assert!(tl.is_paused());
        assert_eq!(tl.elapsed_hns_at(1_200), 500 * 10_000);

        tl.resume_at(1_500); // paused 1000 ms
        tl.resume_at(2_000); // no-op
        assert!(!tl.is_paused());
        assert_eq!(tl.elapsed_hns_at(2_500), 1_500 * 10_000);
    }

    #[test]
    fn timeline_stays_monotonic_if_counter_regresses() {
        let tl = ActiveTimeline::new(1_000, 100);
        assert_eq!(tl.elapsed_hns_at(50), 0);
        let t1 = tl.elapsed_hns_at(1_100);
        let t2 = tl.elapsed_hns_at(900);
        assert_eq!(t1, 1_000 * 10_000);
        assert_eq!(t2, t1);
    }

    #[test]
    fn timestamp_and_duration_math() {
        assert_eq!(ActiveClock::video_frame_timestamp_hns(0, 30), 0);
        assert_eq!(ActiveClock::video_frame_timestamp_hns(30, 30), 10_000_000);
        assert_eq!(ActiveClock::video_frame_timestamp_hns(15, 60), 2_500_000);
        assert_eq!(ActiveClock::video_frame_duration_hns(30), 333_333);
        assert_eq!(ActiveClock::video_frame_duration_hns(60), 166_666);
        assert_eq!(ActiveClock::video_frame_duration_hns(0), 10_000_000);

        assert_eq!(ActiveClock::audio_sample_timestamp_hns(48_000, 48_000), 10_000_000);
        assert_eq!(ActiveClock::audio_sample_duration_hns(480, 48_000), 100_000);
        assert_eq!(ActiveClock::audio_sample_timestamp_hns(44_100, 44_100), 10_000_000);
        assert_eq!(ActiveClock::audio_sample_duration_hns(1_024, 0), 10_240_000_000);
    }
}
