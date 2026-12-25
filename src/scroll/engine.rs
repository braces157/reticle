//! The scroll-capture loop. It only sees a [`ScrollSurface`], so it also runs against a
//! simulated page in tests.

use super::pace::Pacer;
use super::stitch::{Frame, Step, Stitcher};
use std::time::Duration;

/// Pages that never end stop at whichever limit comes first.
pub const MAX_ROWS: usize = 30_000;
pub const MAX_PIXELS: usize = 48_000_000;

/// Steps in a row without movement before the content counts as finished.
const MAX_STALLS: u32 = 3;
const MAX_MISSES: u32 = 4;
/// Steps in a row through featureless content before giving up on finding more.
const MAX_BLIND_STEPS: u32 = 8;

const FIRST_LOOK: Duration = Duration::from_millis(60);
const POLL: Duration = Duration::from_millis(40);
/// Some apps wait a moment before their smooth scroll starts.
const NO_MOTION_GRACE: Duration = Duration::from_millis(400);
const SETTLE_LIMIT: Duration = Duration::from_millis(1500);
/// How long a view that only nearly stands still is given to stop for good.
const NEARLY_STILL_GRACE: Duration = Duration::from_millis(500);
/// Most that one step's smooth scroll teaches the following ones to wait.
const MAX_LEARNT_WAIT: Duration = Duration::from_millis(500);
const PAUSE_POLL: Duration = Duration::from_millis(80);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Run,
    Paused,
    /// Stop and keep what was captured.
    Finish,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    ReachedEnd,
    Stopped,
    SizeLimit,
    /// Content kept changing too much to line up.
    LostTrack,
    NothingScrolled,
}

pub struct Captured {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub reason: EndReason,
}

pub trait ScrollSurface {
    /// A cheap view of the region, used while waiting for it to settle. Its channel order is the
    /// surface's own.
    fn grab(&mut self) -> Result<Frame, String>;
    /// The color-accurate RGBA view to stitch once `settled` has stopped changing.
    fn grab_final(&mut self, settled: &Frame) -> Result<Frame, String> {
        Ok(settled.clone())
    }
    /// Scrolls towards the end of the content for positive `delta`, in wheel units.
    fn scroll(&mut self, delta: i32) -> Result<(), String>;
    /// The display scale of the region, 1.0 for 100%.
    fn scale(&self) -> f32 {
        1.0
    }
    /// Called when a step moved nothing and nothing ever has. `true` if there is another way of
    /// scrolling to try.
    fn switch_method(&mut self) -> bool {
        false
    }
    fn sleep(&mut self, duration: Duration);
    fn control(&mut self) -> Control;
    /// Told how far the capture has got, before each step and while paused.
    fn progress(&mut self, _stitcher: &Stitcher, _paused: bool) {}
}

/// Whether two views show the same picture, ignoring a caret or other tiny animation.
fn similar(a: &Frame, b: &Frame) -> bool {
    let stride = a.width * 4;
    a.pixels
        .chunks_exact(stride)
        .zip(b.pixels.chunks_exact(stride))
        .filter(|(x, y)| x != y)
        .nth(a.height / 32)
        .is_none()
}

/// Waits for smooth scrolling and lazy loading to finish.
struct Settled {
    /// The view to stitch.
    frame: Frame,
    /// The grab it came from, against which the next step's movement shows.
    grab: Frame,
    /// How long the view kept changing.
    moving: Duration,
}

/// A view that is all one color looks still while it moves, so none is accepted sooner than
/// `floor`: as long as content has been seen to keep moving.
fn settle(
    surface: &mut impl ScrollSurface,
    before: Option<&Frame>,
    floor: Duration,
) -> Result<Settled, String> {
    surface.sleep(FIRST_LOOK);
    let mut waited = FIRST_LOOK;
    let mut moving = Duration::ZERO;
    let mut last = surface.grab()?;
    loop {
        surface.sleep(POLL);
        waited += POLL;
        let grab = surface.grab()?;
        let moved = before.is_none_or(|before| !similar(before, &grab));
        let same = last.pixels == grab.pixels;
        if !same {
            moving = waited;
        }
        // Mostly blank content barely differs while it is still moving, so wait for two views
        // that are the same; only something that keeps animating is let through as similar.
        let still = same || (waited >= NEARLY_STILL_GRACE && similar(&last, &grab));
        let settled = still && (moved || waited >= NO_MOTION_GRACE) && waited >= floor;
        if settled
            || waited >= SETTLE_LIMIT
            || matches!(surface.control(), Control::Finish | Control::Cancel)
        {
            return Ok(Settled {
                frame: surface.grab_final(&grab)?,
                grab,
                moving,
            });
        }
        last = grab;
    }
}

/// Scrolls and stitches until the content ends or the user stops. `None` means cancelled.
pub fn run(
    surface: &mut impl ScrollSurface,
    max_pixels: usize,
) -> Result<Option<Captured>, String> {
    let first = settle(surface, None, Duration::ZERO)?;
    let (first, mut seen) = (first.frame, first.grab);
    // How long this app's scrolling takes to come to rest.
    let mut wait = Duration::ZERO;
    // A selection bigger than the limit is cut to it.
    let max_rows = MAX_ROWS.min(max_pixels / first.width).max(1);
    let mut stitcher = Stitcher::new(first);
    let mut pacer = Pacer::new(surface.scale());
    let (mut stalls, mut misses) = (0, 0);
    // The step to take back after it overshot.
    let mut rewind: Option<i32> = None;

    let reason = loop {
        match surface.control() {
            Control::Cancel => return Ok(None),
            Control::Finish => break EndReason::Stopped,
            Control::Paused => {
                surface.progress(&stitcher, true);
                surface.sleep(PAUSE_POLL);
                continue;
            }
            Control::Run => {}
        }
        surface.progress(&stitcher, false);
        if let Some(delta) = rewind.take() {
            // Line up with what is already captured before carrying on.
            log::info!("Scroll step: rewinding {delta}");
            surface.scroll(-delta)?;
            let back = settle(surface, Some(&seen), wait)?;
            seen = back.grab;
            stitcher.push(back.frame, 0);
            continue;
        }

        let delta = pacer.next_delta(stitcher.band());
        surface.scroll(delta)?;
        let next = settle(surface, Some(&seen), wait)?;
        seen = next.grab;
        wait = wait.max(next.moving).min(MAX_LEARNT_WAIT);

        let step = stitcher.push(next.frame, pacer.expected_shift(delta));
        log::info!(
            "Scroll step: wheel {delta} gave {step:?}, {} rows",
            stitcher.rows()
        );
        match step {
            Step::Advanced { dy, blind } => {
                (stalls, misses) = (0, 0);
                if !blind {
                    pacer.observe(delta, dy);
                }
                if stitcher.blind_steps() >= MAX_BLIND_STEPS {
                    break EndReason::ReachedEnd;
                }
            }
            Step::Unchanged if !stitcher.has_measured_movement() && surface.switch_method() => {}
            Step::Unchanged | Step::Retreated => {
                stalls += 1;
                if stalls >= MAX_STALLS {
                    break EndReason::ReachedEnd;
                }
                pacer.stalled();
                // Lazily loaded pages need a moment before there is more to reveal.
                surface.sleep(Duration::from_millis(250) * stalls);
            }
            Step::NoOverlap => {
                // The content did move, so this is not the end of it.
                stalls = 0;
                misses += 1;
                if misses >= MAX_MISSES {
                    break EndReason::LostTrack;
                }
                // Overshot: go back, then take a smaller step.
                pacer.back_off();
                rewind = Some(delta);
            }
        }
        if stitcher.rows() >= max_rows {
            break EndReason::SizeLimit;
        }
    };

    if surface.control() == Control::Cancel {
        return Ok(None);
    }
    let reason = match reason {
        EndReason::ReachedEnd if !stitcher.has_measured_movement() => EndReason::NothingScrolled,
        other => other,
    };
    let (width, height, rgba) = stitcher.finish(max_rows);
    Ok(Some(Captured {
        width,
        height,
        rgba,
        reason,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{DefaultHasher, Hash, Hasher};

    const W: usize = 240;

    /// Gray levels for line-structured, never-repeating "text".
    fn text(seed: usize, x: usize, row: usize) -> u8 {
        let (line, within) = (row / 22, row % 22);
        let mut hasher = DefaultHasher::new();
        (seed + line, x / 7, within / 3).hash(&mut hasher);
        if within < 14 && hasher.finish().is_multiple_of(3) {
            30
        } else {
            250
        }
    }

    /// A scrollable document seen through a viewport, with smooth scrolling.
    struct Page {
        view: usize,
        header: usize,
        footer: usize,
        sidebar: usize,
        /// Width of a browser-style scrollbar over the right edge.
        scrollbar: usize,
        /// Content rows, `W` gray pixels each.
        content: Vec<u8>,
        px_per_notch: usize,
        notch_only: bool,
        target: usize,
        shown: usize,
        scrolls: usize,
        stop_after: usize,
        pauses: usize,
        cancel: bool,
        caret: bool,
        grabs: usize,
        /// Largest preview to ask for; none unless the width is set.
        preview_limits: (usize, usize),
        preview: Option<Frame>,
        /// Ignores scrolling until another method is tried.
        deaf: bool,
        /// A picture that stays put behind light text, as in chat apps.
        wallpaper: bool,
        /// A back-to-top button floating over the bottom right corner.
        button: bool,
        /// Views stitched while the page was still moving.
        early: usize,
    }

    impl Page {
        fn new(view: usize, len: usize) -> Self {
            Self {
                view,
                header: 0,
                footer: 0,
                sidebar: 0,
                scrollbar: 0,
                content: (0..len)
                    .flat_map(|row| (0..W).map(move |x| text(0, x, row)))
                    .collect(),
                px_per_notch: 100,
                notch_only: false,
                target: 0,
                shown: 0,
                scrolls: 0,
                stop_after: usize::MAX,
                pauses: 0,
                cancel: false,
                caret: false,
                grabs: 0,
                preview_limits: (0, 0),
                preview: None,
                deaf: false,
                wallpaper: false,
                button: false,
                early: 0,
            }
        }

        fn len(&self) -> usize {
            self.content.len() / W
        }

        fn band(&self) -> usize {
            self.view - self.header - self.footer
        }

        fn on_button(&self, x: usize, y: usize) -> bool {
            let (dx, dy) = (x as isize - 205, y as isize - (self.view as isize - 30));
            self.button && dx * dx + dy * dy <= 144
        }

        fn chrome(&self, seed: usize, x: usize, y: usize) -> u8 {
            if y == 0 { 0 } else { text(seed, x, y) }
        }

        /// A track over the full height, its thumb inset by 2px on each side.
        fn bar(&self, x: usize, y: usize) -> u8 {
            let thumb = self.view * self.view / self.len().max(self.view);
            let end = self.len().saturating_sub(self.band()).max(1);
            let top = (self.view - thumb) * self.shown / end;
            let inset = x >= W - self.scrollbar + 2 && x < W - 2;
            if inset && (top..top + thumb).contains(&y) {
                100
            } else {
                220
            }
        }

        fn body(&self, x: usize, row: usize) -> u8 {
            self.content.get(row * W + x).copied().unwrap_or(250)
        }

        /// What a perfect capture of `height` rows contains.
        fn ideal(&self, x: usize, y: usize, height: usize) -> u8 {
            if y < self.header {
                self.chrome(1_000_000, x, self.header - 1 - y)
            } else if y >= height - self.footer {
                self.chrome(2_000_000, x, y - (height - self.footer))
            } else {
                self.body(x, y - self.header)
            }
        }

        fn capture(&mut self, reason: EndReason) -> Captured {
            let out = run(self, MAX_PIXELS)
                .expect("capture")
                .expect("not cancelled");
            assert_eq!(out.reason, reason, "height {}", out.height);
            out
        }

        fn assert_exact(&self, out: &Captured, label: &str) {
            assert_eq!(out.width, W - self.scrollbar, "{label}");
            for y in 0..out.height {
                for x in self.sidebar..out.width {
                    assert_eq!(
                        out.rgba[(y * out.width + x) * 4],
                        self.ideal(x, y, out.height),
                        "{label}: wrong pixel at ({x}, {y}) of {}",
                        out.height
                    );
                }
            }
        }

        fn assert_complete(&mut self, label: &str) {
            let out = self.capture(EndReason::ReachedEnd);
            assert_eq!(
                out.height,
                self.header + self.len() + self.footer,
                "{label}"
            );
            self.assert_exact(&out, label);
        }
    }

    impl ScrollSurface for Page {
        fn grab(&mut self) -> Result<Frame, String> {
            // Ease towards the target so early grabs land mid-animation.
            let gap = self.target as isize - self.shown as isize;
            self.shown = (self.shown as isize + gap - gap / 2) as usize;
            self.grabs += 1;
            let mut rgba = Vec::with_capacity(W * self.view * 4);
            for y in 0..self.view {
                for x in 0..W {
                    let gray = if x >= W - self.scrollbar {
                        self.bar(x, y)
                    } else if self.on_button(x, y) {
                        120
                    } else if y < self.header {
                        self.chrome(1_000_000, x, self.header - 1 - y)
                    } else if y >= self.view - self.footer {
                        self.chrome(2_000_000, x, y - (self.view - self.footer))
                    } else if x < self.sidebar {
                        text(3_000_000, x, y)
                    } else if self.caret
                        && self.grabs.is_multiple_of(2)
                        && (100..102).contains(&x)
                        && (60..72).contains(&y)
                    {
                        0
                    } else {
                        let content = self.body(x, self.shown + y - self.header);
                        match (self.wallpaper, content < 128) {
                            (false, _) => content,
                            (true, true) => 200,
                            (true, false) => (20 + (y % 150) / 3 + x / 12) as u8,
                        }
                    };
                    rgba.extend_from_slice(&[gray, gray, gray, 255]);
                }
            }
            Ok(Frame {
                width: W,
                height: self.view,
                pixels: rgba,
            })
        }

        fn grab_final(&mut self, settled: &Frame) -> Result<Frame, String> {
            self.early += usize::from(self.shown != self.target);
            Ok(settled.clone())
        }

        fn switch_method(&mut self) -> bool {
            std::mem::take(&mut self.deaf)
        }

        fn scroll(&mut self, delta: i32) -> Result<(), String> {
            if self.deaf {
                return Ok(());
            }
            let ppn = self.px_per_notch as isize;
            let moved = if self.notch_only {
                (delta / 120) as isize * ppn
            } else {
                delta as isize * ppn / 120
            };
            let end = self.len().saturating_sub(self.band()) as isize;
            self.target = (self.target as isize + moved).clamp(0, end) as usize;
            self.scrolls += 1;
            Ok(())
        }

        fn sleep(&mut self, _duration: Duration) {}

        fn control(&mut self) -> Control {
            if self.cancel {
                Control::Cancel
            } else if self.scrolls >= self.stop_after {
                Control::Finish
            } else if self.pauses > 0 && self.scrolls == 2 {
                self.pauses -= 1;
                Control::Paused
            } else {
                Control::Run
            }
        }

        fn progress(&mut self, stitcher: &Stitcher, _paused: bool) {
            let (width, height) = self.preview_limits;
            if width > 0 {
                self.preview = Some(stitcher.preview(width, height));
            }
        }
    }

    #[test]
    fn text_over_a_still_wallpaper_is_stitched_whole() {
        for view in [300, 600] {
            let mut page = Page::new(view, 2400);
            page.wallpaper = true;
            let out = page.capture(EndReason::ReachedEnd);
            assert_eq!(out.height, page.len(), "view {view}");
            // The wallpaper lands wherever it was on screen; the text must be exactly right.
            for (i, pixel) in out.rgba.as_chunks::<4>().0.iter().enumerate() {
                assert_eq!(
                    pixel[0] == 200,
                    page.content[i] < 128,
                    "view {view}, pixel {i}"
                );
            }
        }
    }

    #[test]
    fn an_app_that_ignores_one_way_of_scrolling_gets_the_other() {
        let mut page = Page::new(300, 2400);
        page.deaf = true;
        page.assert_complete("after switching");
    }

    #[test]
    fn the_preview_shows_the_image_built_so_far() {
        let mut page = Page::new(300, 2400);
        page.preview_limits = (W, usize::MAX);
        let out = page.capture(EndReason::ReachedEnd);
        let preview = page.preview.expect("previewed");
        assert_eq!((preview.width, preview.height), (W, out.height));
        assert!(preview.pixels == out.rgba);

        // Shrunk to half size and limited to the newest rows.
        let mut page = Page::new(300, 2400);
        page.preview_limits = (W / 2, 100);
        let out = page.capture(EndReason::ReachedEnd);
        let preview = page.preview.expect("previewed");
        assert_eq!((preview.width, preview.height), (W / 2, 100));
        let first = out.height - 200;
        for (i, pixel) in preview.pixels.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % (W / 2), i / (W / 2));
            let sum: u32 = [(0, 0), (1, 0), (0, 1), (1, 1)]
                .map(|(dx, dy)| u32::from(out.rgba[((first + 2 * y + dy) * W + 2 * x + dx) * 4]))
                .iter()
                .sum();
            assert_eq!(u32::from(pixel[0]), sum / 4, "at ({x}, {y})");
        }
    }

    #[test]
    fn small_and_full_size_regions_stitch_the_whole_page_exactly() {
        for view in [120, 240, 600, 1000] {
            for px_per_notch in [40, 100, 150] {
                let mut page = Page::new(view, 2400);
                page.px_per_notch = px_per_notch;
                page.assert_complete(&format!("view {view}, {px_per_notch}px/notch"));
            }
        }
    }

    #[test]
    fn sticky_header_and_footer_appear_once() {
        for view in [220, 500, 900] {
            let mut page = Page::new(view, 2000);
            (page.header, page.footer) = (44, 30);
            page.assert_complete(&format!("sticky bars, view {view}"));
        }
    }

    #[test]
    fn the_scrollbar_is_left_out() {
        for view in [220, 500, 900] {
            let mut page = Page::new(view, 2000);
            (page.scrollbar, page.header) = (12, 44);
            page.assert_complete(&format!("scrollbar, view {view}"));
        }
    }

    #[test]
    fn a_block_near_the_right_edge_is_not_taken_for_a_scrollbar() {
        let mut page = Page::new(400, 2000);
        for row in 300..500 {
            page.content[row * W + W - 20..row * W + W - 8].fill(100);
        }
        page.assert_complete("right-hand block");
    }

    #[test]
    fn a_fixed_sidebar_does_not_break_alignment() {
        let mut page = Page::new(500, 1800);
        page.sidebar = 70;
        page.assert_complete("sidebar");
    }

    #[test]
    fn apps_that_only_scroll_whole_notches_still_work() {
        let mut page = Page::new(600, 2000);
        page.notch_only = true;
        page.assert_complete("notch only");

        // One notch is taller than the selection: nothing can be stitched, so say so.
        let mut small = Page::new(100, 2000);
        (small.notch_only, small.px_per_notch) = (true, 150);
        let out = small.capture(EndReason::LostTrack);
        small.assert_exact(&out, "too small");
    }

    #[test]
    fn stopping_after_an_overshoot_does_not_scroll_again() {
        let mut page = Page::new(100, 2000);
        (page.notch_only, page.px_per_notch) = (true, 150);
        // The probe moves nothing; the second scroll is a whole notch, past the selection.
        page.stop_after = 2;
        let out = page.capture(EndReason::Stopped);
        assert_eq!((page.scrolls, out.height), (2, 100));
    }

    #[test]
    fn blank_stretches_are_crossed_without_losing_content() {
        let mut page = Page::new(300, 2400);
        page.content[800 * W..1500 * W].fill(250);
        let out = page.capture(EndReason::ReachedEnd);
        // Offsets through featureless content are estimates, so compare what has ink.
        let ink = |rows: &mut dyn Iterator<Item = Vec<u8>>| -> Vec<Vec<u8>> {
            rows.filter(|row| row.iter().any(|&v| v != 250)).collect()
        };
        let got = ink(&mut out
            .rgba
            .as_chunks::<{ W * 4 }>()
            .0
            .iter()
            .map(|row| row.iter().step_by(4).copied().collect()));
        let want = ink(&mut page
            .content
            .as_chunks::<W>()
            .0
            .iter()
            .map(|row| row.to_vec()));
        assert_eq!(got.len(), want.len());
        assert!(got == want);
    }

    /// Rows with anything on them, which is what has to survive estimated offsets.
    fn inked(rows: &[u8], width: usize) -> Vec<&[u8]> {
        rows.chunks(width)
            .filter(|row| row.iter().any(|&v| v != 250))
            .collect()
    }

    #[test]
    fn a_blank_view_is_not_mistaken_for_a_still_one() {
        let mut page = Page::new(300, 4000);
        page.content[1200 * W..3000 * W].fill(250);
        page.capture(EndReason::ReachedEnd);
        assert_eq!(page.early, 0);
    }

    /// A panel of one color taller than the selection, and white space under sticky bars: nothing
    /// in either says how far the page moved, and neither may end the capture or move the bars.
    #[test]
    fn flat_stretches_keep_the_capture_going() {
        for (shade, bars) in [(60, (0, 0)), (250, (44, 30)), (60, (44, 30))] {
            let mut page = Page::new(300, 2400);
            (page.header, page.footer) = bars;
            page.content[800 * W..1500 * W].fill(shade);
            let out = page.capture(EndReason::ReachedEnd);
            let gray: Vec<u8> = out.rgba.iter().step_by(4).copied().collect();
            assert_eq!(
                out.height,
                bars.0 + 2400 + bars.1,
                "shade {shade}, {bars:?}"
            );
            let want: Vec<u8> = (0..out.height)
                .flat_map(|y| (0..W).map(move |x| (x, y)))
                .map(|(x, y)| page.ideal(x, y, out.height))
                .collect();
            assert!(
                inked(&gray, W) == inked(&want, W),
                "shade {shade}, {bars:?}"
            );
        }
    }

    #[test]
    fn a_floating_button_appears_once() {
        for view in [220, 500, 900] {
            let mut page = Page::new(view, 2400);
            page.button = true;
            let out = page.capture(EndReason::ReachedEnd);
            assert_eq!(out.height, page.len(), "view {view}");
            // Where the last view has it; everywhere else is the page without it.
            let end = page.len() - view;
            for (i, pixel) in out.rgba.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (i % W, i / W);
                let there = y >= end && page.on_button(x, y - end);
                let want = if there { 120 } else { page.content[i] };
                assert_eq!(pixel[0], want, "view {view}, at ({x}, {y})");
            }
        }
    }

    /// Identical rules down the page line up in many places. All that can be told apart must be;
    /// only how often they repeat at the very end cannot be known.
    #[test]
    fn identical_thin_lines_do_not_drift() {
        let mut page = Page::new(400, 3000);
        for (row, line) in page.content.chunks_mut(W).enumerate() {
            line.fill(if row % 42 >= 40 { 200 } else { 250 });
        }
        let out = page.capture(EndReason::ReachedEnd);
        assert!(out.height >= page.len(), "{}", out.height);
        let gray: Vec<u8> = out.rgba.iter().step_by(4).copied().collect();
        assert!(gray[..page.content.len()] == page.content);
    }

    #[test]
    fn stopping_keeps_everything_captured_so_far() {
        let mut page = Page::new(400, 6000);
        page.stop_after = 5;
        let out = page.capture(EndReason::Stopped);
        assert!(out.height > 800 && out.height < 6000, "{}", out.height);
        page.assert_exact(&out, "stopped");
    }

    #[test]
    fn content_that_cannot_scroll_is_reported_and_captured_once() {
        for caret in [false, true] {
            let mut page = Page::new(300, 300);
            page.caret = caret;
            let out = page.capture(EndReason::NothingScrolled);
            assert_eq!(out.height, 300);
        }
    }

    #[test]
    fn endless_pages_stop_at_the_size_limit() {
        let mut page = Page::new(400, 6000);
        let out = run(&mut page, W * 1000).unwrap().unwrap();
        assert_eq!(out.reason, EndReason::SizeLimit);
        assert_eq!(out.height, 1000);
        page.assert_exact(&out, "size limit");
    }

    #[test]
    fn a_selection_bigger_than_the_size_limit_is_cut_to_it() {
        let mut page = Page::new(400, 6000);
        let out = run(&mut page, W * 300).unwrap().unwrap();
        assert_eq!(out.reason, EndReason::SizeLimit);
        assert_eq!(out.height, 300);
        page.assert_exact(&out, "cut selection");
    }

    /// Recovering from an overshoot can scroll back above where the capture started.
    #[test]
    fn going_back_above_the_start_keeps_the_view_it_started_on() {
        let mut page = Page::new(300, 2000);
        let mut view_at = |row| {
            (page.shown, page.target) = (row, row);
            page.grab().expect("view")
        };
        let (first, above, below) = (view_at(500), view_at(430), view_at(590));

        let mut stitcher = Stitcher::new(first.clone());
        assert_eq!(stitcher.push(above.clone(), 0), Step::Retreated);
        assert!(stitcher.finish(MAX_ROWS).2 == first.pixels, "stopped there");

        let mut stitcher = Stitcher::new(first);
        stitcher.push(above, 0);
        let step = stitcher.push(below, 160);
        assert_eq!(
            step,
            Step::Advanced {
                dy: 160,
                blind: false
            }
        );
        let (_, height, rgba) = stitcher.finish(MAX_ROWS);
        assert_eq!(height, 390);
        let gray: Vec<u8> = rgba.iter().step_by(4).copied().collect();
        assert!(gray == page.content[500 * W..890 * W]);
    }

    #[test]
    fn pausing_holds_the_scroll_and_cancel_discards() {
        let mut page = Page::new(400, 1600);
        page.pauses = 20;
        page.assert_complete("paused midway");
        assert_eq!(page.pauses, 0);

        let mut cancelled = Page::new(400, 1600);
        cancelled.cancel = true;
        assert!(run(&mut cancelled, MAX_PIXELS).unwrap().is_none());
        assert_eq!(cancelled.scrolls, 0);
    }
}
