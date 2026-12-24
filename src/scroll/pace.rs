//! Scroll speed: how far to move on each step.
//!
//! The same wheel input travels very different distances between apps and DPI scales, and a step
//! that suits a full screen jumps clean past a small selection, leaving nothing to stitch on. So
//! the step is sized from the height that scrolls, then corrected by what the screen actually did:
//!
//! - Small regions advance about a third of their height and keep the rest as overlap.
//! - Tall regions advance up to 60%, so a full screen does not crawl.
//! - Every confirmed shift recalibrates pixels-per-wheel-unit for the app under the pointer.
//! - An overshoot halves the step and measures afresh; a stall grows it to whole notches.

pub const WHEEL_DELTA: i32 = 120;
const MIN_DELTA: i32 = 8;
const MAX_DELTA: i32 = 40 * WHEEL_DELTA;
/// A browser at 100% scaling travels about 100px per notch.
const TYPICAL_PX_PER_UNIT: f32 = 100.0 / 120.0;

/// Fraction of the scrolling height to advance per step.
pub fn step_fraction(band: usize) -> f32 {
    (0.3 + band as f32 / 3000.0).clamp(0.35, 0.6)
}

#[derive(Default)]
pub struct Pacer {
    px_per_unit: Option<f32>,
    last_delta: i32,
    stalls: i32,
    /// Cap left by an overshoot, until a step is measured again.
    ceiling: Option<i32>,
    sub_notch_stall: bool,
    notch_only: bool,
    outlier: bool,
}

impl Pacer {
    /// Wheel delta for the next step, given the height of the scrolling band in pixels.
    pub fn next_delta(&mut self, band: usize) -> i32 {
        let mut delta = match self.px_per_unit {
            Some(ppu) => band as f32 * step_fraction(band) / ppu,
            // Unknown app: probe gently in case it travels 1.5px per unit.
            None => (band as f32 * 0.2 / 1.5).min(WHEEL_DELTA as f32),
        };
        if self.last_delta > 0 {
            delta = delta.min(self.last_delta as f32 * 4.0);
        }
        if let Some(ceiling) = self.ceiling {
            delta = delta.min(ceiling as f32);
        }
        let mut delta = delta.round() as i32;
        if self.stalls > 0 {
            delta = delta.max(self.stalls * WHEEL_DELTA);
        }
        // Some apps ignore partial notches entirely.
        if self.notch_only {
            delta = (delta / WHEEL_DELTA).max(1) * WHEEL_DELTA;
        }
        self.last_delta = delta.clamp(MIN_DELTA, MAX_DELTA);
        self.last_delta
    }

    pub fn expected_shift(&self, delta: i32) -> usize {
        (delta as f32 * self.px_per_unit.unwrap_or(TYPICAL_PX_PER_UNIT)).round() as usize
    }

    /// Records that `delta` moved the content `dy` pixels.
    pub fn observe(&mut self, delta: i32, dy: usize) {
        let sample = dy as f32 / delta as f32;
        match self.px_per_unit {
            // One short step is usually the end of the page, not a slower app.
            Some(known) if sample < known * 0.6 && !self.outlier => self.outlier = true,
            Some(known) => {
                self.px_per_unit = Some((known + sample) / 2.0);
                self.outlier = false;
            }
            None => self.px_per_unit = Some(sample),
        }
        self.notch_only |= self.sub_notch_stall && delta >= WHEEL_DELTA;
        self.sub_notch_stall = false;
        self.stalls = 0;
        self.ceiling = None;
    }

    /// The last step moved nothing.
    pub fn stalled(&mut self) {
        self.sub_notch_stall |= self.last_delta < WHEEL_DELTA;
        self.stalls += 1;
    }

    /// The last step jumped further than the views overlap, so the estimate was wrong.
    pub fn back_off(&mut self) {
        self.ceiling = Some((self.last_delta / 2).max(MIN_DELTA));
        self.px_per_unit = None;
        self.notch_only = false;
        self.stalls = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the pacer against an app that travels `px_per_notch` until it settles.
    fn settled_shift(band: usize, px_per_notch: usize) -> usize {
        let mut pacer = Pacer::default();
        let mut shift = 0;
        for _ in 0..6 {
            let delta = pacer.next_delta(band);
            shift = delta as usize * px_per_notch / WHEEL_DELTA as usize;
            pacer.observe(delta, shift);
        }
        shift
    }

    #[test]
    fn step_scales_with_region_height_and_app_speed() {
        for px_per_notch in [40, 100, 150, 300] {
            for band in [100, 200, 500, 1000, 1440, 2160] {
                let shift = settled_shift(band, px_per_notch);
                let wanted = band as f32 * step_fraction(band);
                assert!(
                    (shift as f32 - wanted).abs() <= wanted * 0.15 + 8.0,
                    "band {band} at {px_per_notch}px/notch moved {shift}, wanted {wanted}"
                );
                assert!(shift < band * 2 / 3, "band {band} left too little overlap");
            }
        }
        assert!(step_fraction(150) < step_fraction(1440));
    }

    #[test]
    fn overshoot_halves_the_step_and_a_stall_reaches_a_whole_notch() {
        let mut pacer = Pacer::default();
        let probe = pacer.next_delta(900);
        pacer.observe(probe, 40);
        let long = pacer.next_delta(900);
        pacer.back_off();
        let retry = pacer.next_delta(900);
        assert!(retry <= long / 2, "{long} then {retry}");
        pacer.observe(retry, retry as usize);
        assert!(
            pacer.next_delta(900) > retry,
            "measuring again lifts the cap"
        );

        let mut small = Pacer::default();
        assert!(small.next_delta(150) < WHEEL_DELTA);
        small.stalled();
        assert_eq!(small.next_delta(150), WHEEL_DELTA);
        small.observe(WHEEL_DELTA, 50);
        assert_eq!(
            small.next_delta(150) % WHEEL_DELTA,
            0,
            "partial notches did nothing"
        );
    }
}
