//! Aligns consecutive views of a scrolling region and keeps only the newly revealed rows.
//!
//! Matching works on a small luminance profile per row. Things that do not scroll have to be told
//! apart from content: sticky headers/footers (rows that stay put), fixed sidebars (columns that
//! stay put) and the scrollbar gutter (ignored while matching, cut from the result once its thumb
//! has been seen to move). The shift is found first, from rows that actually changed; only then
//! are the rows that stayed behind classed as sticky. A wallpaper that stays put behind the content
//! changes every row's brightness, so where that keeps views from lining up, their edges are
//! compared instead. A small widget floating over the content (a back-to-top button, a chat bubble)
//! is painted over with what the next view shows was under it, so it appears only once.

use std::ops::Range;

/// One top-down view of the scrolling region, 4 bytes per pixel. Stitched views are RGBA.
#[derive(Clone)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

impl Frame {
    /// The pixels of row `y`.
    fn line(&self, y: usize) -> &[u8] {
        &self.pixels[y * self.width * 4..][..self.width * 4]
    }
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
/// The same for edges, where a background showing through leaves a little of itself behind.
const EDGE_TOLERANCE: u8 = 20;
/// Share of the evidence a shift must explain to be beyond doubt.
const CLEAR_SCORE: f32 = 0.85;
/// Per channel difference above which two pixels differ.
const PIXEL_TOLERANCE: u8 = 8;
/// Halo cleaned away along with a floating widget: its shadow and soft edges.
const FLOAT_MARGIN: usize = 8;
/// More of the view than this standing still is a background, not a widget.
const FLOAT_PERCENT: usize = 8;

struct Profile {
    cols: usize,
    rows: usize,
    data: Vec<u8>,
    /// How far one cell may differ, and a row's cells on average, before two rows differ.
    tolerance: u8,
    drift: u32,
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
            tolerance: CELL_TOLERANCE,
            drift: 2,
        }
    }

    /// How each column differs from the one before it. A wallpaper or gradient that stays put
    /// behind scrolling content changes every row's brightness, but hardly its edges.
    fn edges(&self) -> Self {
        let data = self
            .data
            .chunks_exact(self.cols)
            .flat_map(|row| {
                let step = |pair: &[u8]| (i16::from(pair[1]) - i16::from(pair[0])).clamp(-127, 127);
                std::iter::once(128).chain(row.windows(2).map(move |pair| (step(pair) + 128) as u8))
            })
            .collect();
        Self {
            data,
            tolerance: EDGE_TOLERANCE,
            drift: 4,
            ..*self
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
            data,
            ..*self
        }
    }

    fn row(&self, y: usize) -> &[u8] {
        &self.data[y * self.cols..(y + 1) * self.cols]
    }

    /// Whether two rows show the same thing, within rendering noise and dithering.
    fn alike(&self, a: &[u8], b: &[u8]) -> bool {
        let mut total = 0u32;
        for (&x, &y) in a.iter().zip(b) {
            let diff = x.abs_diff(y);
            if diff > self.tolerance {
                return false;
            }
            total += u32::from(diff);
        }
        total <= self.drift * a.len() as u32
    }

    /// A row has detail when it differs from the one above; only such rows can pin an offset.
    fn has_detail(&self, y: usize) -> bool {
        y > 0 && !self.alike(self.row(y), self.row(y - 1))
    }

    /// Whether every row in `band` looks like the first, leaving nothing to line up.
    fn is_blank(&self, band: std::ops::Range<usize>) -> bool {
        let first = self.row(band.start);
        band.into_iter().all(|y| self.alike(self.row(y), first))
    }
}

fn luma(&[r, g, b, _]: &[u8; 4]) -> u32 {
    (54 * u32::from(r) + 183 * u32::from(g) + 19 * u32::from(b)) >> 8
}

/// Columns that changed in place between two views. Fixed sidebars and margins never do, and
/// would otherwise hide the movement of the columns that really scroll.
fn moving_columns(prev: &Profile, cur: &Profile) -> Vec<usize> {
    let mut activity = vec![0usize; cur.cols];
    for y in 0..cur.rows {
        for (col, count) in activity.iter_mut().enumerate() {
            *count += usize::from(prev.row(y)[col].abs_diff(cur.row(y)[col]) > cur.tolerance);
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
        let stayed = cur.alike(prev.row(y), cur.row(y));
        let moved = if from_bottom {
            y >= dy && cur.alike(prev.row(y), cur.row(y - dy))
        } else {
            y + dy < height && cur.alike(cur.row(y), prev.row(y + dy))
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
    /// `blind` marks blank content that may turn out to be overscan. `measured` says `dy` was
    /// matched against the picture rather than assumed.
    By {
        dy: isize,
        blind: bool,
        measured: bool,
    },
    Unknown,
}

/// Finds how far the content moved between two views. Only rows that changed at both ends of the
/// shift are evidence: whatever stayed put (sticky bars, blank space) says nothing either way.
/// `expected` breaks ties on repetitive content, `band` is the part of the view known to scroll,
/// and `trust` says that `expected` has been borne out, so it may stand where nothing speaks
/// against it. The flag returned says whether one shift explains what moved beyond doubt.
fn find_shift(
    prev: &Profile,
    cur: &Profile,
    expected: isize,
    band: Range<usize>,
    trust: bool,
) -> (Shift, bool) {
    let height = cur.rows;
    let changed: Vec<bool> = (0..height)
        .map(|y| !cur.alike(prev.row(y), cur.row(y)))
        .collect();
    // The edge under a sticky bar is not detail of the content, and would back a chance shift.
    let detail = |p: &Profile| -> Vec<bool> {
        (0..height)
            .map(|y| y != band.start && p.has_detail(y))
            .collect()
    };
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
                    _ => cur.alike(prev.row(other), cur.row(y)),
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
        if best >= CLEAR_SCORE || rival <= best - 0.2 {
            // Thin lines can score the same a pixel off, where the rows that would give it away
            // are not evidence. Every changed row counts in choosing between neighbours.
            let unexplained = |dy: isize| {
                ((-dy).max(0) as usize..(height as isize - dy.max(0)) as usize)
                    .filter(|&y| {
                        let other = (y as isize + dy) as usize;
                        changed[y] && !cur.alike(prev.row(other), cur.row(y))
                    })
                    .count()
            };
            let dy = supported()
                .filter(|c| (c.dy - pick.dy).abs() <= 2 && c.score() >= best - 0.01)
                .min_by_key(|c| (unexplained(c.dy), (c.dy - pick.dy).abs()))
                .map_or(pick.dy, |c| c.dy);
            let shift = Shift::By {
                dy,
                blind: false,
                measured: true,
            };
            return (shift, best >= CLEAR_SCORE);
        }
    }

    // Flat panels and blank gutters leave too little that moved at both ends to count, but a shift
    // under which the whole overlap matches, edges included, is as good as measured.
    let from_expected = |dy: isize| (dy - expected).abs();
    let whole = (1..=reach)
        .filter(|&dy| {
            let overlap = band.start..band.end.saturating_sub(dy as usize).max(band.start);
            cur_detail[overlap.clone()].contains(&true)
                && overlap
                    .into_iter()
                    .all(|y| cur.alike(prev.row(y + dy as usize), cur.row(y)))
        })
        .min_by_key(|&dy| from_expected(dy));
    if let Some(dy) = whole {
        let shift = Shift::By {
            dy,
            blind: false,
            measured: true,
        };
        return (shift, false);
    }

    // Too little detail to measure: assume the expected shift, never against visible evidence.
    // A flat panel filling the view gives none at all, and then a trusted expectation stands.
    let assumed = candidates
        .iter()
        .filter(|c| c.miss == 0 && c.dy > 0 && (c.support > 0 || trust))
        .filter(|c| c.dy >= expected / 2 && c.dy <= expected * 3 / 2)
        .min_by_key(|c| (c.support == 0, from_expected(c.dy)))
        .map_or(Shift::Unknown, |c| Shift::By {
            dy: c.dy,
            blind: true,
            measured: false,
        });
    (assumed, false)
}

/// Whether the edges of two views line up beyond doubt.
fn edges_line_up(prev: &Profile, cur: &Profile, expected: isize, band: Range<usize>) -> bool {
    let (prev, cur) = (prev.edges(), cur.edges());
    let columns = moving_columns(&prev, &cur);
    find_shift(
        &prev.select(&columns),
        &cur.select(&columns),
        expected,
        band,
        false,
    )
    .1
}

/// Accumulates a tall image from successive views of one region.
pub struct Stitcher {
    width: usize,
    height: usize,
    reference: Frame,
    profile: Profile,
    /// The view the capture began on, kept while nothing has been stitched and recovery has moved
    /// `reference` above it.
    origin: Option<Frame>,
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
    /// From the leftmost to the rightmost of every column that has ever scrolled.
    reach: Option<Range<usize>>,
    /// View pixels found to float above the content, row by row; empty when there are none.
    floating: Vec<bool>,
    /// Profile columns with any such pixel.
    covered_columns: Vec<bool>,
    /// Content rows at the top of earlier views that still overlap the latest one.
    earlier: Vec<i64>,
    /// Whether the position of `reference` in the content was matched rather than assumed.
    aligned: bool,
    /// Whether something stays put behind the content, so that edges are compared.
    backdrop: bool,
    measured: bool,
    /// Whether views failed to line up since the last shift that was matched.
    unsure: bool,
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
            origin: None,
            rows: Vec::new(),
            tail: Vec::new(),
            position: 0,
            covered: 0,
            header: 0,
            footer: 0,
            columns: Vec::new(),
            reach: None,
            floating: Vec::new(),
            covered_columns: Vec::new(),
            earlier: Vec::new(),
            aligned: false,
            backdrop: false,
            measured: false,
            unsure: false,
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
        let cur = if self.backdrop { cur.edges() } else { cur };
        let prev = &self.profile;
        let changed = (0..height)
            .filter(|&y| !cur.alike(prev.row(y), cur.row(y)))
            .count();

        // Judge blankness inside what is already known to scroll.
        let band = self.header..height - self.footer;
        let known = self.clear_of_floating(self.columns.clone());
        let (seen_prev, seen_cur) = (prev.select(&known), cur.select(&known));
        let prev_blank = seen_prev.is_blank(band.clone());
        let cur_blank = seen_cur.is_blank(band.clone());
        if changed <= height / 200 && !cur_blank {
            return Step::Unchanged;
        }

        let moving = moving_columns(prev, &cur);
        let columns = self.clear_of_floating(moving.clone());
        // A blinking caret or a spinner changes a few rows in a few columns. That is not scrolling.
        if changed > 0 && changed * 20 < height && columns.len() <= cur.cols / 16 {
            return Step::Unchanged;
        }

        let expected = expected.min(band.len());
        let shift = match (prev_blank, cur_blank) {
            (true, true) => Shift::By {
                dy: expected as isize,
                blind: true,
                measured: false,
            },
            // Nothing visible before can be lost or repeated, so keep all the new content.
            (true, false) => {
                let blank = seen_prev.row(band.start);
                let first = band.clone().find(|&y| !cur.alike(blank, seen_cur.row(y)));
                Shift::By {
                    dy: first.map_or(expected, |y| expected.max(band.end - y)) as isize,
                    blind: false,
                    measured: false,
                }
            }
            // The old content scrolled fully out of view.
            (false, true) => {
                let blank = seen_cur.row(band.start);
                let last = band.clone().rfind(|&y| !cur.alike(blank, seen_prev.row(y)));
                Shift::By {
                    dy: last.map_or(expected, |y| expected.max(y + 1 - band.start)) as isize,
                    blind: true,
                    measured: false,
                }
            }
            (false, false) => {
                let (shift, clear) = find_shift(
                    &prev.select(&columns),
                    &cur.select(&columns),
                    expected as isize,
                    band.clone(),
                    self.measured && !self.unsure,
                );
                // Where edges line up beyond doubt and brightness does not, something behind the
                // content is in the way, and it will stay there.
                if !clear
                    && !self.backdrop
                    && edges_line_up(prev, &cur, expected as isize, band.clone())
                {
                    self.backdrop = true;
                    self.profile = self.profile.edges();
                    return self.push(frame, expected);
                }
                shift
            }
        };

        match shift {
            Shift::By { dy: 0, .. } => Step::Unchanged,
            Shift::By { dy, .. } if dy < 0 => {
                self.position += dy as i64;
                let left = std::mem::replace(&mut self.reference, frame);
                if self.rows.is_empty() {
                    // With nothing stitched yet, the first retreat is the one leaving the start.
                    self.origin.get_or_insert(left);
                }
                self.profile = cur;
                self.aligned = true;
                self.unsure = false;
                Step::Retreated
            }
            Shift::By {
                dy,
                blind,
                measured,
            } => {
                let dy = dy as usize;
                let (mut header, mut footer) = (self.header, self.footer);
                // Against an assumed shift, blank rows pass for sticky ones: keep what is known.
                if measured || !self.measured {
                    let scope = if blind { &known } else { &columns };
                    let (a, b) = (prev.select(scope), cur.select(scope));
                    header = sticky_rows(&a, &b, dy, false);
                    footer = sticky_rows(&a, &b, dy, true);
                    // A sticky bar that mostly held still is still there, whatever one view says.
                    if self.footer > footer {
                        let held = (height - self.footer..height)
                            .filter(|&y| b.alike(a.row(y), b.row(y)))
                            .count();
                        if held * 10 >= self.footer * 7 {
                            footer = self.footer;
                        }
                    }
                }
                if !blind {
                    if let (Some(&first), Some(&last)) = (moving.first(), moving.last()) {
                        let (start, end) = self
                            .reach
                            .take()
                            .map_or((first, last + 1), |r| (r.start, r.end));
                        self.reach = Some(start.min(first)..end.max(last + 1));
                    }
                    self.columns = moving;
                }
                if measured {
                    self.look_for_thumb(&frame, header..height - footer);
                }
                self.header = header;
                self.unsure &= !measured;
                self.append(frame, cur, dy, footer, blind, measured);
                Step::Advanced {
                    dy,
                    blind: !measured,
                }
            }
            // A scroll that overshoots changes far more than a tenth of the view.
            Shift::Unknown if changed * 10 <= height => Step::Unchanged,
            Shift::Unknown => {
                self.unsure = true;
                Step::NoOverlap
            }
        }
    }

    fn append(
        &mut self,
        frame: Frame,
        profile: Profile,
        dy: usize,
        footer: usize,
        blind: bool,
        measured: bool,
    ) {
        let stride = self.width * 4;
        let end = self.height - footer;
        if self.rows.is_empty() {
            // The image starts where the capture did, not where recovery went back to.
            let (top, view) = match &self.origin {
                Some(origin) => (0, origin),
                None => (self.position, &self.reference),
            };
            self.rows.extend_from_slice(&view.pixels[..end * stride]);
            self.covered = top + end as i64;
            self.origin = None;
        }
        if measured {
            let floating = self.find_floating(&frame, dy, self.header..end);
            self.set_floating(floating);
        }
        self.uncover(&frame, dy, self.header..end);
        self.aligned = measured;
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

    /// `columns` without those a floating widget sits on, which would count against the true
    /// shift. An empty list stands for every column, and it stays as it was if none would be left.
    fn clear_of_floating(&self, columns: Vec<usize>) -> Vec<usize> {
        if self.floating.is_empty() {
            return columns;
        }
        let clear = |col: &usize| !self.covered_columns.get(*col).copied().unwrap_or(false);
        let kept: Vec<usize> = if columns.is_empty() {
            (0..self.covered_columns.len()).filter(clear).collect()
        } else {
            columns.iter().copied().filter(clear).collect()
        };
        if kept.is_empty() { columns } else { kept }
    }

    /// Remembers which pixels float, and the profile columns they are in.
    fn set_floating(&mut self, floating: Vec<bool>) {
        let usable = self.width - (self.width / 12).min(24);
        let cols = usable.clamp(1, MAX_COLUMNS);
        let width = self.width;
        self.covered_columns = (0..cols)
            .map(|col| {
                let (x0, x1) = (col * usable / cols, (col + 1) * usable / cols);
                floating
                    .chunks_exact(width)
                    .any(|row| row[x0..x1].contains(&true))
            })
            .collect();
        self.floating = floating;
    }

    /// The pixels spanned by columns that scroll, which leaves out fixed sidebars.
    fn scrolling_span(&self) -> Range<usize> {
        let usable = self.width - (self.width / 12).min(24);
        let cols = usable.clamp(1, MAX_COLUMNS);
        let Some(reach) = &self.reach else {
            return 0..self.width;
        };
        // Past the last column lies the gutter left out of matching.
        let end = if reach.end >= cols {
            self.width
        } else {
            reach.end * usable / cols
        };
        reach.start * usable / cols..end
    }

    /// Pixels that stayed where they were although the content moved `dy` rows under them.
    fn find_floating(&self, cur: &Frame, dy: usize, band: Range<usize>) -> Vec<bool> {
        if self.backdrop {
            return Vec::new();
        }
        let width = self.width;
        let pixel = |frame: &Frame, x: usize, y: usize| {
            let at = (y * width + x) * 4;
            [frame.pixels[at], frame.pixels[at + 1], frame.pixels[at + 2]]
        };
        let differ = |a: [u8; 3], b: [u8; 3]| (0..3).any(|c| a[c].abs_diff(b[c]) > PIXEL_TOLERANCE);
        let prev = &self.reference;
        let across = self.scrolling_span();
        let mut stayed = vec![false; width * band.len()];
        for y in band.clone() {
            // A row that is exactly the one `dy` away has simply scrolled.
            let scrolled = if y + dy < band.end {
                cur.line(y) == prev.line(y + dy)
            } else {
                y >= band.start + dy && cur.line(y - dy) == prev.line(y)
            };
            if scrolled {
                continue;
            }
            for x in across.clone() {
                let here = pixel(cur, x, y);
                if differ(here, pixel(prev, x, y)) {
                    continue;
                }
                // Scrolled content would show what was `dy` rows down, or have taken what was
                // here `dy` rows up.
                stayed[(y - band.start) * width + x] = if y + dy < band.end {
                    differ(here, pixel(prev, x, y + dy))
                } else {
                    y >= band.start + dy && differ(pixel(cur, x, y - dy), here)
                };
            }
        }
        // A widget also leaves a mismatch `dy` rows above itself, where what it hid should have
        // turned up. That place is not floating.
        let found: Vec<(usize, usize)> = band
            .clone()
            .flat_map(|y| across.clone().map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let at = (y - band.start) * width + x;
                stayed[at] && !(y + dy < band.end && stayed[at + dy * width])
            })
            .collect();
        if found.is_empty() || found.len() * 100 > across.len() * band.len() * FLOAT_PERCENT {
            return Vec::new();
        }
        let mut floating = vec![false; width * self.height];
        for (x, y) in found {
            for row in y.saturating_sub(FLOAT_MARGIN)..(y + FLOAT_MARGIN + 1).min(self.height) {
                floating[row * width + x.saturating_sub(FLOAT_MARGIN)
                    ..row * width + (x + FLOAT_MARGIN + 1).min(width)]
                    .fill(true);
            }
        }
        floating
    }

    /// Paints over floating widgets already in the image with what `cur`, `dy` rows further on,
    /// shows was under them. A step shorter than a widget uncovers only part of it, so every
    /// earlier view that `cur` still overlaps is gone over again.
    fn uncover(&mut self, cur: &Frame, dy: usize, band: Range<usize>) {
        let position = self.position + dy as i64;
        self.earlier.push(self.position);
        self.earlier
            .retain(|&top| top + (band.end as i64) > position + band.start as i64);
        if self.floating.is_empty() {
            return;
        }
        let (width, stride) = (self.width, self.width * 4);
        // The content row the image starts with.
        let first = self.covered - (self.rows.len() / stride) as i64;
        for at in (0..self.floating.len()).filter(|&at| self.floating[at]) {
            let (x, y) = (at % width, at / width);
            for &top in &self.earlier {
                let content = top + y as i64;
                let (row, seen) = (content - first, content - position);
                if row < 0 || (row as usize + 1) * stride > self.rows.len() {
                    continue;
                }
                // Visible in `cur`, and not under the widget there as well.
                if seen < band.start as i64 || seen >= band.end as i64 {
                    continue;
                }
                let source = seen as usize * width + x;
                if !self.floating[source] {
                    let to = row as usize * stride + x * 4;
                    self.rows[to..to + 4].copy_from_slice(&cur.pixels[source * 4..][..4]);
                }
            }
        }
    }

    /// Lays the last view over the end of the image. What a floating widget hides there was
    /// never seen, so the widget is left where it is now rather than also where it was before.
    fn end_with_last_view(&mut self) {
        let stride = self.width * 4;
        // The content row the image starts with.
        let top = self.covered - (self.rows.len() / stride) as i64;
        for y in self.header..self.height - self.footer {
            let row = self.position + y as i64 - top;
            if row >= 0 && (row as usize + 1) * stride <= self.rows.len() {
                let at = row as usize * stride;
                self.rows[at..at + stride]
                    .copy_from_slice(&self.reference.pixels[y * stride..(y + 1) * stride]);
            }
        }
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

    /// A small copy of the newest rows, to show progress: at most `max_width` wide and
    /// `max_height` tall.
    pub fn preview(&self, max_width: usize, max_height: usize) -> Frame {
        let content_width = self.content_width();
        let factor = content_width.div_ceil(max_width).max(1);
        let width = (content_width / factor).max(1);
        let rows = self.rows();
        let height = (rows / factor).clamp(1, max_height);
        let first = rows.saturating_sub(height * factor);
        // Averaging a few pixels of each block keeps text from shimmering, at little cost.
        let step = (factor / 4).max(1);
        let mut pixels = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            let sources: Vec<&[u8]> = (0..factor)
                .step_by(step)
                .map(|dy| self.row((first + y * factor + dy).min(rows - 1)))
                .collect();
            for x in 0..width {
                let (mut sum, mut count) = ([0u32; 3], 0);
                for row in &sources {
                    for dx in (0..factor).step_by(step) {
                        let pixel = &row[(x * factor + dx) * 4..][..3];
                        for (total, &channel) in sum.iter_mut().zip(pixel) {
                            *total += u32::from(channel);
                        }
                        count += 1;
                    }
                }
                pixels.extend(sum.map(|total| (total / count) as u8));
                pixels.push(255);
            }
        }
        Frame {
            width,
            height,
            pixels,
        }
    }

    /// Row `y` of the image as it stands.
    fn row(&self, y: usize) -> &[u8] {
        let stride = self.width * 4;
        let (source, y) = if self.rows.is_empty() {
            (&self.origin.as_ref().unwrap_or(&self.reference).pixels, y)
        } else {
            let committed = self.rows.len() / stride;
            if y < committed {
                (&self.rows, y)
            } else {
                (&self.tail, y - committed)
            }
        };
        &source[y * stride..][..stride]
    }

    /// Returns `(width, height, rgba)`, at most `max_rows` tall.
    pub fn finish(mut self, max_rows: usize) -> (usize, usize, Vec<u8>) {
        let width = self.content_width();
        let stride = self.width * 4;
        if !self.floating.is_empty() && self.aligned {
            self.end_with_last_view();
        }
        let mut rgba = if self.rows.is_empty() {
            self.origin.unwrap_or(self.reference).pixels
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
