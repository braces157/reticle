//! Aligns consecutive views of a scrolling region and keeps only the newly revealed rows.
//!
//! Matching works on a small luminance profile per row. Things that do not scroll have to be told
//! apart from content: sticky headers/footers (rows that stay put), fixed sidebars (columns that
//! stay put) and the scrollbar gutter (ignored while matching, cut from the result once its thumb
//! has been seen to move). The shift is found first, from rows that actually changed; only then
//! are the rows that stayed behind classed as sticky.

use std::ops::Range;

/// One top-down view of the scrolling region, 4 bytes per pixel. Stitched views are RGBA.
#[derive(Clone)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The view moved `dy` rows down. `blind` marks blank content where `dy` had to be assumed.
    Advanced {
        dy: usize,
        blind: bool,
    },
    Unchanged,
    /// The view moved back up, typically while recovering from an overshoot.
    Retreated,
    /// The two views share nothing we can trust, so appending would leave a gap.
    NoOverlap,
}

const MAX_COLUMNS: usize = 128;
/// Widest strip along the right edge searched for a scrollbar.
const SCROLLBAR_ZONE: usize = 64;
/// Luminance difference (0..=255) above which two profile cells count as different.
const CELL_TOLERANCE: u8 = 10;

struct Profile {
    cols: usize,
    rows: usize,
    data: Vec<u8>,
}

impl Profile {
    fn new(frame: &Frame) -> Self {
        // Scrollbar thumbs move on every step, so the right gutter never takes part.
        let usable = frame.width - (frame.width / 12).min(24);
        let cols = usable.clamp(1, MAX_COLUMNS);
        let mut data = Vec::with_capacity(cols * frame.height);
        for row in frame.pixels.chunks_exact(frame.width * 4) {
            for col in 0..cols {
                let (x0, x1) = (col * usable / cols, (col + 1) * usable / cols);
                let sum: u32 = row[x0 * 4..x1 * 4]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(luma)
                    .sum();
                data.push((sum / (x1 - x0) as u32) as u8);
            }
        }
        Self {
            cols,
            rows: frame.height,
            data,
        }
    }

    /// The same rows restricted to `columns`; every column when `columns` is empty.
    fn select(&self, columns: &[usize]) -> Self {
        let data: Vec<u8> = if columns.is_empty() {
            self.data.clone()
        } else {
            self.data
                .chunks_exact(self.cols)
                .flat_map(|row| columns.iter().map(|&col| row[col]))
                .collect()
        };
        Self {
            cols: data.len() / self.rows,
            rows: self.rows,
            data,
        }
    }

    fn row(&self, y: usize) -> &[u8] {
        &self.data[y * self.cols..(y + 1) * self.cols]
    }

    /// A row has detail when it differs from the one above; only such rows can pin an offset.
    fn has_detail(&self, y: usize) -> bool {
        y > 0 && !same_row(self.row(y), self.row(y - 1))
    }

    /// Whether every row in `band` looks like the first, leaving nothing to line up.
    fn is_blank(&self, band: std::ops::Range<usize>) -> bool {
        let first = self.row(band.start);
        band.into_iter().all(|y| same_row(self.row(y), first))
    }
}

fn luma(&[r, g, b, _]: &[u8; 4]) -> u32 {
    (54 * u32::from(r) + 183 * u32::from(g) + 19 * u32::from(b)) >> 8
}

fn same_row(a: &[u8], b: &[u8]) -> bool {
    let mut total = 0u32;
    for (&x, &y) in a.iter().zip(b) {
        let diff = x.abs_diff(y);
        if diff > CELL_TOLERANCE {
            return false;
        }
        total += u32::from(diff);
    }
    total <= 2 * a.len() as u32
}

/// Columns that changed in place between two views. Fixed sidebars and margins never do, and
/// would otherwise hide the movement of the columns that really scroll.
fn moving_columns(prev: &Profile, cur: &Profile) -> Vec<usize> {
    let mut activity = vec![0usize; cur.cols];
    for y in 0..cur.rows {
        for (col, count) in activity.iter_mut().enumerate() {
            *count += usize::from(prev.row(y)[col].abs_diff(cur.row(y)[col]) > CELL_TOLERANCE);
        }
    }
    let busiest = activity.iter().copied().max().unwrap_or(0);
    let threshold = (busiest * 15 / 100).max(2);
    (0..cur.cols)
        .filter(|&col| activity[col] >= threshold)
        .collect()
}

/// Rows along one edge that stayed put while the content moved `dy` past them: sticky headers
/// and footers, title bars, taskbars.
fn sticky_rows(prev: &Profile, cur: &Profile, dy: usize, from_bottom: bool) -> usize {
    let height = cur.rows;
    let mut run = 0;
    for step in 0..height * 45 / 100 {
        let y = if from_bottom { height - 1 - step } else { step };
        let stayed = same_row(prev.row(y), cur.row(y));
        let moved = if from_bottom {
            y >= dy && same_row(prev.row(y), cur.row(y - dy))
        } else {
            y + dy < height && same_row(cur.row(y), prev.row(y + dy))
        };
        match (stayed, moved) {
            (true, false) => run = step + 1,
            (false, true) => break,
            // Blank rows, carets and animations say nothing either way.
            _ => {}
        }
    }
    run
}

/// One column over `band`, in shades coarse enough to absorb dithering.
fn shades(frame: &Frame, x: usize, band: Range<usize>) -> Vec<u8> {
    let pixels = frame.pixels.as_chunks::<4>().0;
    band.map(|y| (luma(&pixels[y * frame.width + x]) / 8) as u8)
        .collect()
}

/// The span of `shade` in `column`, if it is one block rather than scattered marks.
fn solid_run(column: &[u8], shade: u8) -> Option<Range<usize>> {
    let start = column.iter().position(|&v| v == shade)?;
    let end = column.iter().rposition(|&v| v == shade)? + 1;
    let filled = column[start..end].iter().filter(|&&v| v == shade).count();
    (filled * 20 >= (end - start) * 19).then_some(start..end)
}

/// Whether a column went from `prev` to `cur` the way a scrollbar thumb does: one solid block slid
/// *down* over an unchanged track while the content went up, which content cannot do. Returns the
/// track shade.
fn thumb_moved(prev: &[u8], cur: &[u8]) -> Option<u8> {
    let mut counts = [0usize; 32];
    for &shade in cur {
        counts[usize::from(shade)] += 1;
    }
    let mut common: Vec<u8> = (0..32).collect();
    common.sort_by_key(|&shade| std::cmp::Reverse(counts[usize::from(shade)]));
    let (first, second) = (common[0], common[1]);
    // A track and its thumb are two flat colors.
    let flat = counts[usize::from(first)] + counts[usize::from(second)];
    if counts[usize::from(second)] == 0 || flat * 100 < cur.len() * 85 {
        return None;
    }
    [(first, second), (second, first)]
        .into_iter()
        .find_map(|(thumb, track)| {
            let (was, now) = (solid_run(prev, thumb)?, solid_run(cur, thumb)?);
            let top = now.start.checked_sub(was.start).filter(|&d| d > 0)?;
            let bottom = now.end.checked_sub(was.end).filter(|&d| d > 0)?;
            let stray = (0..cur.len())
                .filter(|y| !was.contains(y) && !now.contains(y) && prev[*y] != cur[*y])
                .count();
            (top.abs_diff(bottom) <= 3 && stray * 50 <= cur.len()).then_some(track)
        })
}

struct Candidate {
    dy: isize,
    support: u32,
    miss: u32,
}

impl Candidate {
    fn score(&self) -> f32 {
        self.support as f32 / (self.support + self.miss).max(1) as f32
    }
}

enum Shift {
    By { dy: isize, blind: bool },
    Unknown,
}

/// Finds how far the content moved between two views. Only rows that changed at both ends of the
/// shift are evidence: whatever stayed put (sticky bars, blank space) says nothing either way.
/// `expected` breaks ties on repetitive content.
fn find_shift(prev: &Profile, cur: &Profile, expected: isize) -> Shift {
    let height = cur.rows;
    let changed: Vec<bool> = (0..height)
        .map(|y| !same_row(prev.row(y), cur.row(y)))
        .collect();
    let detail = |p: &Profile| -> Vec<bool> { (0..height).map(|y| p.has_detail(y)).collect() };
    let (prev_detail, cur_detail) = (detail(prev), detail(cur));
    let reach = (height - (height / 8).max(24).min(height)) as isize;

    let candidates: Vec<Candidate> = (-reach..=reach)
        .map(|dy| {
            let start = (-dy).max(0) as usize;
            let end = (height as isize - dy.max(0)) as usize;
            let (mut support, mut miss) = (0, 0);
            let mut last: Option<(usize, bool)> = None;
            for y in start..end {
                let other = (y as isize + dy) as usize;
                if !changed[y] || !changed[other] {
                    continue;
                }
                let detailed = prev_detail[other] || cur_detail[y];
                // Two rows that each repeat the row above compare like the pair before them.
                let same = match last {
                    Some((above, same)) if !detailed && above + 1 == y => same,
                    _ => same_row(prev.row(other), cur.row(y)),
                };
                last = Some((y, same));
                match (same, detailed) {
                    (true, true) => support += 2,
                    (true, false) => {}
                    (false, true) => miss += 2,
                    (false, false) => miss += 1,
                }
            }
            Candidate { dy, support, miss }
        })
        .collect();

    // A real shift lines up most of what moved; chance alignments only ever explain a few rows.
    let most = candidates.iter().map(|c| c.support).max().unwrap_or(0);
    let floor = (most / 4).max(8);
    let supported = || candidates.iter().filter(|c| c.support >= floor);
    let best = supported().map(Candidate::score).fold(0.0, f32::max);
    if best >= 0.6
        && let Some(pick) = supported()
            .filter(|c| c.score() >= best - 0.01)
            .min_by_key(|c| (c.dy - expected).abs())
    {
        // Animated regions lower the score; accept that only when one offset clearly wins.
        let rival = supported()
            .filter(|c| (c.dy - pick.dy).abs() > 2)
            .map(Candidate::score)
            .fold(0.0, f32::max);
        if best >= 0.85 || rival <= best - 0.2 {
            return Shift::By {
                dy: pick.dy,
                blind: false,
            };
        }
    }

    // Too little detail to measure: assume the expected shift, never against visible evidence.
    candidates
        .iter()
        .filter(|c| c.miss == 0 && c.support > 0)
        .filter(|c| c.dy >= expected / 2 && c.dy <= expected * 3 / 2)
        .min_by_key(|c| (c.dy - expected).abs())
        .map_or(Shift::Unknown, |c| Shift::By {
            dy: c.dy,
            blind: true,
        })
}

/// Accumulates a tall image from successive views of one region.
pub struct Stitcher {
    width: usize,
    height: usize,
    reference: Frame,
    profile: Profile,
    /// Committed rows above the sticky footer. Empty until the view first moves.
    rows: Vec<u8>,
    /// Sticky footer of the newest appended view.
    tail: Vec<u8>,
    /// Content row shown at the top of `reference`.
    position: i64,
    /// Content rows `0..covered` are already in `rows`.
    covered: i64,
    header: usize,
    footer: usize,
    /// Profile columns seen to scroll; empty until then.
    columns: Vec<usize>,
    measured: bool,
    /// Length of `rows` before the current run of assumed shifts, so it can be undone.
    blind_mark: Option<usize>,
    blind_steps: u32,
    /// Confirmed steps examined for a scrollbar thumb.
    compared: u32,
    /// For each column counting from the right edge: steps with a thumb, and the track shade.
    thumbs: Vec<(u32, u8)>,
}

impl Stitcher {
    pub fn new(first: Frame) -> Self {
        let profile = Profile::new(&first);
        Self {
            width: first.width,
            height: first.height,
            reference: first,
            profile,
            rows: Vec::new(),
            tail: Vec::new(),
            position: 0,
            covered: 0,
            header: 0,
            footer: 0,
            columns: Vec::new(),
            measured: false,
            blind_mark: None,
            blind_steps: 0,
            compared: 0,
            thumbs: Vec::new(),
        }
    }

    /// Height the image would have if capture stopped now.
    pub fn rows(&self) -> usize {
        if self.rows.is_empty() {
            self.height
        } else {
            self.rows.len() / (self.width * 4) + self.footer
        }
    }

    /// Height of the part of the view that scrolls.
    pub fn band(&self) -> usize {
        (self.height - self.footer)
            .saturating_sub(self.header)
            .max(self.height * 2 / 5)
    }

    /// Whether any movement was confirmed by matching content.
    pub fn has_measured_movement(&self) -> bool {
        self.measured
    }

    pub fn blind_steps(&self) -> u32 {
        self.blind_steps
    }

    /// `expected` is the predicted downward shift in rows.
    pub fn push(&mut self, frame: Frame, expected: usize) -> Step {
        if frame.width != self.width || frame.height != self.height {
            return Step::NoOverlap;
        }
        let height = self.height;
        let cur = Profile::new(&frame);
        let prev = &self.profile;
        let changed = (0..height)
            .filter(|&y| !same_row(prev.row(y), cur.row(y)))
            .count();

        // Judge blankness inside what is already known to scroll.
        let band = self.header..height - self.footer;
        let (seen_prev, seen_cur) = (prev.select(&self.columns), cur.select(&self.columns));
        let prev_blank = seen_prev.is_blank(band.clone());
        let cur_blank = seen_cur.is_blank(band.clone());
        if changed <= height / 200 && !cur_blank {
            return Step::Unchanged;
        }

        let columns = moving_columns(prev, &cur);
        // A blinking caret or a spinner changes a few rows in a few columns. That is not scrolling.
        if changed > 0 && changed * 20 < height && columns.len() <= cur.cols / 16 {
            return Step::Unchanged;
        }

        let expected = expected.min(band.len());
        let shift = match (prev_blank, cur_blank) {
            (true, true) => Shift::By {
                dy: expected as isize,
                blind: true,
            },
            // Nothing visible before can be lost or repeated, so keep all the new content.
            (true, false) => {
                let blank = seen_prev.row(band.start);
                let first = band.clone().find(|&y| !same_row(blank, seen_cur.row(y)));
                Shift::By {
                    dy: first.map_or(expected, |y| expected.max(band.end - y)) as isize,
                    blind: false,
                }
            }
            // The old content scrolled fully out of view.
            (false, true) => {
                let blank = seen_cur.row(band.start);
                let last = band.clone().rfind(|&y| !same_row(blank, seen_prev.row(y)));
                Shift::By {
                    dy: last.map_or(expected, |y| expected.max(y + 1 - band.start)) as isize,
                    blind: true,
                }
            }
            (false, false) => find_shift(
                &prev.select(&columns),
                &cur.select(&columns),
                expected as isize,
            ),
        };

        match shift {
            Shift::By { dy: 0, .. } => Step::Unchanged,
            Shift::By { dy, .. } if dy < 0 => {
                self.position += dy as i64;
                self.reference = frame;
                self.profile = cur;
                Step::Retreated
            }
            Shift::By { dy, blind } => {
                let dy = dy as usize;
                let scope = if blind { &self.columns } else { &columns };
                let (a, b) = (prev.select(scope), cur.select(scope));
                let header = sticky_rows(&a, &b, dy, false);
                let mut footer = sticky_rows(&a, &b, dy, true);
                // A sticky bar that mostly held still is still there, whatever one view says.
                if self.footer > footer {
                    let held = (height - self.footer..height)
                        .filter(|&y| same_row(a.row(y), b.row(y)))
                        .count();
                    if held * 10 >= self.footer * 7 {
                        footer = self.footer;
                    }
                }
                if !blind {
                    self.columns = columns;
                    self.look_for_thumb(&frame, header..height - footer);
                }
                self.header = header;
                self.append(frame, cur, dy, footer, blind);
                Step::Advanced { dy, blind }
            }
            // A scroll that overshoots changes far more than a tenth of the view.
            Shift::Unknown if changed * 10 <= height => Step::Unchanged,
            Shift::Unknown => Step::NoOverlap,
        }
    }

    fn append(&mut self, frame: Frame, profile: Profile, dy: usize, footer: usize, blind: bool) {
        let stride = self.width * 4;
        let end = self.height - footer;
        if self.rows.is_empty() {
            self.rows
                .extend_from_slice(&self.reference.pixels[..end * stride]);
            self.covered = self.position + end as i64;
        }
        self.position += dy as i64;
        if blind {
            self.blind_mark.get_or_insert(self.rows.len());
            self.blind_steps += 1;
        } else {
            self.blind_mark = None;
            self.blind_steps = 0;
            self.measured = true;
        }
        let from = (self.covered - self.position).clamp(0, end as i64) as usize;
        if from < end {
            self.rows
                .extend_from_slice(&frame.pixels[from * stride..end * stride]);
            self.covered = self.position + end as i64;
        }
        self.tail.clear();
        self.tail.extend_from_slice(&frame.pixels[end * stride..]);
        self.footer = footer;
        self.reference = frame;
        self.profile = profile;
    }

    /// Compares `cur` with the previous view for a thumb on the move.
    fn look_for_thumb(&mut self, cur: &Frame, band: Range<usize>) {
        self.compared += 1;
        self.thumbs
            .resize(SCROLLBAR_ZONE.min(self.width / 6), (0, 0));
        for (from_right, (steps, track)) in self.thumbs.iter_mut().enumerate() {
            let x = self.width - 1 - from_right;
            let prev = shades(&self.reference, x, band.clone());
            if let Some(shade) = thumb_moved(&prev, &shades(cur, x, band.clone())) {
                *steps += 1;
                *track = shade;
            }
        }
    }

    /// Width left once a scrollbar along the right edge is cut away.
    fn content_width(&self) -> usize {
        let moved = |&(steps, _): &(u32, u8)| steps > 0 && steps * 2 >= self.compared;
        // The leftmost group at least three columns wide: thinner is a rule or a border.
        let Some(left) = self.thumbs.windows(3).rposition(|w| w.iter().all(moved)) else {
            return self.width;
        };
        let (left, track) = (left + 2, self.thumbs[left + 2].1);
        let mut width = self.width - 1 - left;
        // The track is usually a little wider than its thumb.
        let band = self.header..self.height - self.footer;
        let floor = width.saturating_sub(12);
        while width > floor {
            let column = shades(&self.reference, width - 1, band.clone());
            if column.iter().filter(|&&v| v == track).count() * 10 < column.len() * 9 {
                break;
            }
            width -= 1;
        }
        width
    }

    /// Returns `(width, height, rgba)`, at most `max_rows` tall.
    pub fn finish(mut self, max_rows: usize) -> (usize, usize, Vec<u8>) {
        let width = self.content_width();
        let stride = self.width * 4;
        let mut rgba = if self.rows.is_empty() {
            self.reference.pixels
        } else {
            // Assumed shifts that never reached more content are blank overscan.
            if let Some(mark) = self.blind_mark {
                self.rows.truncate(mark);
            }
            self.rows
                .truncate(max_rows.saturating_sub(self.footer) * stride);
            self.rows.append(&mut self.tail);
            self.rows
        };
        rgba.truncate(max_rows * stride);
        let height = rgba.len() / stride;
        if width < self.width {
            // Close up the rows in place; each one only ever moves towards the start.
            for y in 1..height {
                rgba.copy_within(y * stride..y * stride + width * 4, y * width * 4);
            }
            rgba.truncate(height * width * 4);
        }
        (width, height, rgba)
    }
}
