use crate::capture::{MIN_SNIP_SIZE, ScreenRect, WindowCandidate};
use egui::{Pos2, Rect, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenPt {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayIntent {
    #[default]
    Still,
    Record,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaptureShape {
    /// Drag any custom rectangle (default).
    #[default]
    Area,
    /// Hover any visible window to highlight it and click to capture its bounds.
    Window,
    /// Capture an entire display monitor (instant on single-monitor via F/click, previewable via Tab).
    FullScreen,
    /// Capture the full virtual desktop across all displays combined (multi-monitor).
    AllDisplays,
}

impl CaptureShape {
    /// Cycles capture mode on `Tab` (`reverse == false`) or `Shift+Tab` (`reverse == true`).
    /// On single-monitor setups `AllDisplays` is omitted because it is identical to `FullScreen`.
    pub fn cycle(self, multi_monitor: bool, reverse: bool) -> Self {
        match (multi_monitor, reverse) {
            (false, false) => match self {
                Self::Area => Self::Window,
                Self::Window => Self::FullScreen,
                Self::FullScreen | Self::AllDisplays => Self::Area,
            },
            (false, true) => match self {
                Self::Area => Self::FullScreen,
                Self::Window => Self::Area,
                Self::FullScreen | Self::AllDisplays => Self::Window,
            },
            (true, false) => match self {
                Self::Area => Self::Window,
                Self::Window => Self::FullScreen,
                Self::FullScreen => Self::AllDisplays,
                Self::AllDisplays => Self::Area,
            },
            (true, true) => match self {
                Self::Area => Self::AllDisplays,
                Self::Window => Self::Area,
                Self::FullScreen => Self::Window,
                Self::AllDisplays => Self::FullScreen,
            },
        }
    }

    /// Cycles capture shape on `Tab` / `Shift+Tab` respecting overlay intent.
    /// In `Record` intent, `AllDisplays` is always excluded (only `Area ↔ Window ↔ FullScreen`).
    pub fn cycle_for_intent(
        self,
        intent: OverlayIntent,
        multi_monitor: bool,
        reverse: bool,
    ) -> Self {
        match intent {
            OverlayIntent::Still => self.cycle(multi_monitor, reverse),
            OverlayIntent::Record => self.cycle(false, reverse),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnipMode {
    /// Unified Snipaste workflow: drag -> adjust handles -> floating toolbar.
    Interactive,
    /// 1-step fast screenshot: drag & release (or click window/display) immediately copies image to clipboard.
    QuickCopy,
    /// Optional 1-step shortcut: drag & release immediately triggers Translate.
    QuickTranslate,
    /// Opens the unified overlay directly in video Record mode.
    Record,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnipCommand {
    CopyImage,
    SavePng,
    PinToScreen,
    OcrCopy,
    Translate,
    ExplainCode,
    QuickAsk,
    /// Scroll the content under the selection and stitch it into one tall image.
    ScrollCapture,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeHandle {
    Nw,
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
}

impl ResizeHandle {
    pub const ALL: [ResizeHandle; 8] = [
        Self::Nw,
        Self::N,
        Self::Ne,
        Self::E,
        Self::Se,
        Self::S,
        Self::Sw,
        Self::W,
    ];

    pub fn anchor_pos(self, rect: Rect) -> Pos2 {
        match self {
            Self::Nw => rect.left_top(),
            Self::N => Pos2::new(rect.center().x, rect.top()),
            Self::Ne => rect.right_top(),
            Self::E => Pos2::new(rect.right(), rect.center().y),
            Self::Se => rect.right_bottom(),
            Self::S => Pos2::new(rect.center().x, rect.bottom()),
            Self::Sw => rect.left_bottom(),
            Self::W => Pos2::new(rect.left(), rect.center().y),
        }
    }

    pub fn phys_anchor(self, rect: ScreenRect) -> ScreenPt {
        let cx = rect.x + rect.width / 2;
        let cy = rect.y + rect.height / 2;
        match self {
            Self::Nw => ScreenPt {
                x: rect.x,
                y: rect.y,
            },
            Self::N => ScreenPt { x: cx, y: rect.y },
            Self::Ne => ScreenPt {
                x: rect.right(),
                y: rect.y,
            },
            Self::E => ScreenPt {
                x: rect.right(),
                y: cy,
            },
            Self::Se => ScreenPt {
                x: rect.right(),
                y: rect.bottom(),
            },
            Self::S => ScreenPt {
                x: cx,
                y: rect.bottom(),
            },
            Self::Sw => ScreenPt {
                x: rect.x,
                y: rect.bottom(),
            },
            Self::W => ScreenPt { x: rect.x, y: cy },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragMode {
    Move {
        grab_x: i32,
        grab_y: i32,
        original: ScreenRect,
    },
    Resize {
        handle: ResizeHandle,
        original: ScreenRect,
        /// Delta from initial click point to the handle's physical edge anchor so dragging a
        /// clamped border handle never jumps inward on the first frame.
        offset_x: i32,
        offset_y: i32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayStage {
    Idle,
    Selecting {
        anchor: ScreenPt,
        current: ScreenPt,
    },
    Adjusting {
        rect: ScreenRect,
        drag: Option<DragMode>,
    },
}

impl OverlayStage {
    pub fn selection_rect(&self) -> Option<ScreenRect> {
        match *self {
            Self::Idle => None,
            Self::Selecting { anchor, current } => Some(ScreenRect::from_points(
                anchor.x, anchor.y, current.x, current.y,
            )),
            Self::Adjusting { rect, .. } => Some(rect),
        }
    }

    pub fn is_adjusting(&self) -> bool {
        matches!(self, Self::Adjusting { .. })
    }
}

/// Converts a logical egui canvas point to physical virtual-screen coordinates.
pub fn logical_to_phys(pos: Pos2, canvas: Rect, bounds: ScreenRect) -> ScreenPt {
    if canvas.width() <= 0.0 || canvas.height() <= 0.0 {
        return ScreenPt {
            x: bounds.x,
            y: bounds.y,
        };
    }
    let nx = ((pos.x - canvas.min.x) / canvas.width()).clamp(0.0, 1.0);
    let ny = ((pos.y - canvas.min.y) / canvas.height()).clamp(0.0, 1.0);
    ScreenPt {
        x: bounds.x + (nx * bounds.width as f32).round() as i32,
        y: bounds.y + (ny * bounds.height as f32).round() as i32,
    }
}

/// Converts a physical virtual-screen rectangle into logical egui canvas coordinates.
pub fn phys_rect_to_logical(rect: ScreenRect, canvas: Rect, bounds: ScreenRect) -> Rect {
    if bounds.width <= 0 || bounds.height <= 0 {
        return Rect::NOTHING;
    }
    let sx = canvas.width() / bounds.width as f32;
    let sy = canvas.height() / bounds.height as f32;
    let min_x = canvas.min.x + (rect.x - bounds.x) as f32 * sx;
    let min_y = canvas.min.y + (rect.y - bounds.y) as f32 * sy;
    let max_x = canvas.min.x + (rect.right() - bounds.x) as f32 * sx;
    let max_y = canvas.min.y + (rect.bottom() - bounds.y) as f32 * sy;
    Rect::from_min_max(Pos2::new(min_x, min_y), Pos2::new(max_x, max_y))
}

/// Hit-tests the 8 resize handles of a logical selection rect within `hit_radius` logical px.
pub fn hit_test_handle(pointer: Pos2, sel_logical: Rect, hit_radius: f32) -> Option<ResizeHandle> {
    let mut best: Option<(ResizeHandle, f32)> = None;
    for handle in ResizeHandle::ALL {
        let dist = pointer.distance(handle.anchor_pos(sel_logical));
        if dist <= hit_radius && best.is_none_or(|(_, d)| dist < d) {
            best = Some((handle, dist));
        }
    }
    best.map(|(h, _)| h)
}

/// Applies a move or resize drag in physical coordinates, clamping to `bounds` and preserving `MIN_SNIP_SIZE`.
pub fn apply_drag(drag: DragMode, cursor: ScreenPt, bounds: ScreenRect) -> ScreenRect {
    match drag {
        DragMode::Move {
            grab_x,
            grab_y,
            original,
        } => {
            let max_x = (bounds.right() - original.width).max(bounds.x);
            let max_y = (bounds.bottom() - original.height).max(bounds.y);
            let new_x = (cursor.x - grab_x).clamp(bounds.x, max_x);
            let new_y = (cursor.y - grab_y).clamp(bounds.y, max_y);
            ScreenRect {
                x: new_x,
                y: new_y,
                width: original.width,
                height: original.height,
            }
        }
        DragMode::Resize {
            handle,
            original,
            offset_x,
            offset_y,
        } => {
            let mut left = original.x;
            let mut top = original.y;
            let mut right = original.right();
            let mut bottom = original.bottom();
            let cx = (cursor.x + offset_x).clamp(bounds.x, bounds.right());
            let cy = (cursor.y + offset_y).clamp(bounds.y, bounds.bottom());

            match handle {
                ResizeHandle::Nw => {
                    left = cx.min(right - MIN_SNIP_SIZE);
                    top = cy.min(bottom - MIN_SNIP_SIZE);
                }
                ResizeHandle::N => {
                    top = cy.min(bottom - MIN_SNIP_SIZE);
                }
                ResizeHandle::Ne => {
                    right = cx.max(left + MIN_SNIP_SIZE);
                    top = cy.min(bottom - MIN_SNIP_SIZE);
                }
                ResizeHandle::E => {
                    right = cx.max(left + MIN_SNIP_SIZE);
                }
                ResizeHandle::Se => {
                    right = cx.max(left + MIN_SNIP_SIZE);
                    bottom = cy.max(top + MIN_SNIP_SIZE);
                }
                ResizeHandle::S => {
                    bottom = cy.max(top + MIN_SNIP_SIZE);
                }
                ResizeHandle::Sw => {
                    left = cx.min(right - MIN_SNIP_SIZE);
                    bottom = cy.max(top + MIN_SNIP_SIZE);
                }
                ResizeHandle::W => {
                    left = cx.min(right - MIN_SNIP_SIZE);
                }
            }

            ScreenRect {
                x: left,
                y: top,
                width: (right - left).max(MIN_SNIP_SIZE),
                height: (bottom - top).max(MIN_SNIP_SIZE),
            }
            .clamp_to(bounds)
        }
    }
}

/// Finds the monitor containing the selection's center (or falls back to full virtual bounds).
pub fn active_monitor_for(
    selection: ScreenRect,
    monitors: &[ScreenRect],
    fallback: ScreenRect,
) -> ScreenRect {
    let cx = selection.x + selection.width / 2;
    let cy = selection.y + selection.height / 2;
    monitors
        .iter()
        .copied()
        .find(|m| cx >= m.x && cx < m.right() && cy >= m.y && cy < m.bottom())
        .unwrap_or(fallback)
}

/// Finds the topmost visible window (in Z-order) containing `pt`.
pub fn window_under_point(pt: ScreenPt, windows: &[WindowCandidate]) -> Option<&WindowCandidate> {
    windows.iter().find(|w| w.rect.contains_point(pt.x, pt.y))
}

/// Finds the monitor (and its 1-based display index) containing `pt`, falling back to `fallback`.
pub fn monitor_under_point(
    pt: ScreenPt,
    monitors: &[ScreenRect],
    fallback: ScreenRect,
) -> (usize, ScreenRect) {
    if let Some((idx, &mon)) = monitors
        .iter()
        .enumerate()
        .find(|(_, m)| m.contains_point(pt.x, pt.y))
    {
        (idx + 1, mon)
    } else if let Some(&first) = monitors.first() {
        (1, first)
    } else {
        (1, fallback)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayChrome {
    pub top: f32,
    pub min: f32,
    pub max: f32,
    pub over: bool,
    pub low: bool,
}

/// Computes mode-bar vertical position and safe vertical bounds matching Reticle-Design-Preview.html.
/// Normally the mode bar sits 12px from the top edge. If the selection's top edge overlaps it,
/// the bar moves to the bottom edge (`low = true`), or tucks inside the top of tall selections.
pub fn compute_overlay_chrome(sel_logical: Option<Rect>, monitor_logical: Rect) -> OverlayChrome {
    let Some(r) = sel_logical else {
        return OverlayChrome {
            top: monitor_logical.top() + 12.0,
            min: monitor_logical.top() + 64.0,
            max: monitor_logical.bottom() - 8.0,
            over: false,
            low: false,
        };
    };
    let cx = monitor_logical.center().x;
    let over = r.left() < cx + 290.0 && r.right() > cx - 290.0;
    if !over || r.top() >= monitor_logical.top() + 68.0 {
        return OverlayChrome {
            top: monitor_logical.top() + 12.0,
            min: monitor_logical.top() + 64.0,
            max: monitor_logical.bottom() - 8.0,
            over,
            low: false,
        };
    }
    if r.bottom() <= monitor_logical.bottom() - 172.0 {
        return OverlayChrome {
            top: monitor_logical.bottom() - 54.0,
            min: monitor_logical.top() + 8.0,
            max: monitor_logical.bottom() - 62.0,
            over,
            low: true,
        };
    }
    OverlayChrome {
        top: r.top() + 16.0,
        min: r.top() + 68.0,
        max: monitor_logical.bottom() - 8.0,
        over,
        low: false,
    }
}

/// Computes top-center position for the mode bar using `compute_overlay_chrome`.
pub fn compute_mode_bar_pos_for_chrome(
    monitor_logical: Rect,
    bar_size: Vec2,
    chrome: OverlayChrome,
) -> Pos2 {
    let margin = 8.0;
    let min_x = monitor_logical.left() + margin;
    let max_x = (monitor_logical.right() - bar_size.x - margin).max(min_x);
    let x = (monitor_logical.center().x - bar_size.x * 0.5).clamp(min_x, max_x);
    let y = chrome.top.clamp(
        monitor_logical.top() + margin,
        (monitor_logical.bottom() - bar_size.y - margin).max(monitor_logical.top() + margin),
    );
    Pos2::new(x, y)
}

/// Computes bottom-edge actions bar position matching preview `belowTop(r, h)`:
/// below selection (`+10`), else above (`-36 - h` to clear dims tag), else inside bottom edge (`-10 - h`).
pub fn compute_actions_bar_below_pos(
    sel_logical: Rect,
    bar_size: Vec2,
    monitor_logical: Rect,
    chrome: OverlayChrome,
    min_x_override: Option<f32>,
) -> Pos2 {
    let below = sel_logical.bottom() + 10.0;
    let y = if below + bar_size.y <= chrome.max {
        below.max(chrome.min)
    } else if sel_logical.top() - 36.0 - bar_size.y >= chrome.min {
        sel_logical.top() - 36.0 - bar_size.y
    } else {
        (sel_logical.bottom() - 10.0 - bar_size.y)
            .clamp(chrome.min, (chrome.max - bar_size.y).max(chrome.min))
    };

    let margin = 8.0;
    let max_x =
        (monitor_logical.right() - bar_size.x - margin).max(monitor_logical.left() + margin);
    let min_x = min_x_override
        .unwrap_or(monitor_logical.left() + margin)
        .clamp(monitor_logical.left() + margin, max_x);
    let x = (sel_logical.center().x - bar_size.x * 0.5).clamp(min_x, max_x);
    Pos2::new(x, y)
}

/// Separate the actual painted controls after the monitor edge has limited horizontal placement.
pub fn avoid_draw_rail(
    mut pos: Pos2,
    size: Vec2,
    rail: Rect,
    monitor: Rect,
    chrome: OverlayChrome,
) -> Pos2 {
    if !rail.expand(4.).intersects(Rect::from_min_size(pos, size)) {
        return pos;
    }
    let above = rail.top() - 8. - size.y;
    let below = rail.bottom() + 8.;
    if below + size.y <= chrome.max && (above < chrome.min || pos.y >= rail.center().y) {
        pos.y = below;
    } else if above >= chrome.min {
        pos.y = above;
    } else if rail.left() - size.x - 8. >= monitor.left() + 8. {
        pos.x = rail.left() - size.x - 8.;
    } else if rail.right() + 8. + size.x <= monitor.right() - 8. {
        pos.x = rail.right() + 8.;
    }
    pos
}

/// Computes left vertical annotation rail position (or horizontal flat fallback when space is tight).
/// Returns `(pos, flat)`.
pub fn compute_draw_rail_pos(
    sel_logical: Rect,
    vertical_size: Vec2,
    flat_size: Vec2,
    monitor_logical: Rect,
    chrome: OverlayChrome,
) -> (Pos2, bool) {
    let avail_h = chrome.max - chrome.min;
    if avail_h < vertical_size.y {
        let min_x = monitor_logical.left() + 8.0;
        let max_x = (monitor_logical.right() - flat_size.x - 8.0).max(min_x);
        let x = (sel_logical.center().x - flat_size.x * 0.5).clamp(min_x, max_x);
        let y = (sel_logical.bottom() - flat_size.y - 10.0)
            .clamp(chrome.min, (chrome.max - flat_size.y).max(chrome.min));
        return (Pos2::new(x, y), true);
    }

    let left_outside = sel_logical.left() - 50.0;
    let x = if left_outside >= monitor_logical.left() + 8.0 {
        left_outside
    } else {
        (sel_logical.left() + 10.0).clamp(
            monitor_logical.left() + 8.0,
            (monitor_logical.right() - vertical_size.x - 8.0).max(monitor_logical.left() + 8.0),
        )
    };
    let ideal_y = sel_logical.center().y - vertical_size.y * 0.5;
    let y = ideal_y.clamp(chrome.min, (chrome.max - vertical_size.y).max(chrome.min));
    (Pos2::new(x, y), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds_1080p() -> ScreenRect {
        ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        }
    }

    #[test]
    fn logical_and_physical_roundtrip_handles_negative_multi_monitor_and_hidpi() {
        let bounds = ScreenRect {
            x: -1920,
            y: 0,
            width: 3840,
            height: 1080,
        };
        // Simulate 150% DPI canvas
        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(2560.0, 720.0));
        let pt = logical_to_phys(Pos2::new(640.0, 360.0), canvas, bounds);
        assert_eq!(pt, ScreenPt { x: -960, y: 540 });

        let sel = ScreenRect {
            x: -960,
            y: 270,
            width: 960,
            height: 540,
        };
        let logical = phys_rect_to_logical(sel, canvas, bounds);
        assert!((logical.min.x - 640.0).abs() < 0.01);
        assert!((logical.min.y - 180.0).abs() < 0.01);
        assert!((logical.width() - 640.0).abs() < 0.01);
        assert!((logical.height() - 360.0).abs() < 0.01);
    }

    #[test]
    fn move_drag_clamps_to_virtual_bounds_preserving_size() {
        let bounds = bounds_1080p();
        let orig = ScreenRect {
            x: 100,
            y: 100,
            width: 300,
            height: 200,
        };
        let drag = DragMode::Move {
            grab_x: 50,
            grab_y: 50,
            original: orig,
        };
        let moved = apply_drag(drag, ScreenPt { x: 2500, y: -200 }, bounds);
        assert_eq!(
            moved,
            ScreenRect {
                x: 1620,
                y: 0,
                width: 300,
                height: 200
            }
        );
    }

    #[test]
    fn resize_drag_enforces_minimum_snip_size() {
        let bounds = bounds_1080p();
        let orig = ScreenRect {
            x: 200,
            y: 200,
            width: 100,
            height: 100,
        };
        let drag = DragMode::Resize {
            handle: ResizeHandle::Nw,
            original: orig,
            offset_x: 0,
            offset_y: 0,
        };
        // Drag past bottom-right corner
        let resized = apply_drag(drag, ScreenPt { x: 500, y: 500 }, bounds);
        assert_eq!(resized.width, MIN_SNIP_SIZE);
        assert_eq!(resized.height, MIN_SNIP_SIZE);
        assert_eq!(resized.right(), 300);
        assert_eq!(resized.bottom(), 300);

        // Grabbing a clamped right-edge handle 6px inside the monitor border causes zero jump.
        let full = bounds_1080p();
        let grab_pt = ScreenPt { x: 1914, y: 540 };
        let anchor = ResizeHandle::E.phys_anchor(full);
        let edge_drag = DragMode::Resize {
            handle: ResizeHandle::E,
            original: full,
            offset_x: anchor.x - grab_pt.x,
            offset_y: anchor.y - grab_pt.y,
        };
        assert_eq!(apply_drag(edge_drag, grab_pt, bounds), full);
    }

    #[test]
    fn actions_and_draw_bars_flip_or_dock_inside_for_edge_and_fullscreen_selections() {
        let monitor = Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1080.0));
        let act = Vec2::new(420.0, 48.0);
        let draw = Vec2::new(40.0, 326.0);
        let mid = Rect::from_min_size(Pos2::new(400.0, 300.0), Vec2::new(400.0, 200.0));
        let chrome = compute_overlay_chrome(Some(mid), monitor);
        let pos_act = compute_actions_bar_below_pos(mid, act, monitor, chrome, None);
        assert_eq!(pos_act, Pos2::new(390., 510.));
        let (pos_draw, flat) =
            compute_draw_rail_pos(mid, draw, Vec2::new(draw.y, draw.x), monitor, chrome);
        assert!(!flat);
        assert_eq!(pos_draw, Pos2::new(350., 237.));

        let chrome = compute_overlay_chrome(Some(monitor), monitor);
        let pos_full_act = compute_actions_bar_below_pos(monitor, act, monitor, chrome, None);
        let (pos_full_draw, _) =
            compute_draw_rail_pos(monitor, draw, Vec2::new(draw.y, draw.x), monitor, chrome);
        assert!(pos_full_act.y >= chrome.min && pos_full_act.y + act.y <= chrome.max);
        assert!(pos_full_draw.y >= chrome.min && pos_full_draw.y + draw.y <= chrome.max);
    }

    #[test]
    fn window_under_point_respects_z_order() {
        let front = WindowCandidate {
            hwnd: 1,
            rect: ScreenRect {
                x: 100,
                y: 100,
                width: 400,
                height: 300,
            },
            title: "Front".to_string(),
        };
        let back = WindowCandidate {
            hwnd: 2,
            rect: ScreenRect {
                x: 0,
                y: 0,
                width: 1000,
                height: 800,
            },
            title: "Back".to_string(),
        };
        let windows = [front.clone(), back.clone()];

        assert_eq!(
            window_under_point(ScreenPt { x: 200, y: 200 }, &windows).map(|w| w.title.as_str()),
            Some("Front")
        );
        assert_eq!(
            window_under_point(ScreenPt { x: 50, y: 50 }, &windows).map(|w| w.title.as_str()),
            Some("Back")
        );
        assert!(window_under_point(ScreenPt { x: 1500, y: 900 }, &windows).is_none());
    }

    #[test]
    fn monitor_under_point_picks_matching_display_and_mode_bar_centers() {
        let mon1 = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mon2 = ScreenRect {
            x: 1920,
            y: 0,
            width: 2560,
            height: 1440,
        };
        let fallback = ScreenRect {
            x: 0,
            y: 0,
            width: 4480,
            height: 1440,
        };
        assert_eq!(
            monitor_under_point(ScreenPt { x: 2200, y: 500 }, &[mon1, mon2], fallback),
            (2, mon2)
        );
        assert_eq!(
            monitor_under_point(ScreenPt { x: 400, y: 400 }, &[mon1, mon2], fallback),
            (1, mon1)
        );

        let mon_log = Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1080.0));
        let bar = Vec2::new(380.0, 48.0);
        let sel = Rect::from_min_size(Pos2::new(200.0, 160.0), Vec2::new(600.0, 220.0));
        let chrome = compute_overlay_chrome(Some(sel), mon_log);
        let pos = compute_mode_bar_pos_for_chrome(mon_log, bar, chrome);
        assert_eq!(pos.x, (1920.0 - 380.0) * 0.5);
        assert_eq!(pos.y, 12.0);
        let act_pos =
            compute_actions_bar_below_pos(sel, Vec2::new(420., 48.), mon_log, chrome, None);
        assert_eq!(act_pos, Pos2::new(290., 390.));
        let (draw_pos, _) = compute_draw_rail_pos(
            sel,
            Vec2::new(40., 326.),
            Vec2::new(326., 40.),
            mon_log,
            chrome,
        );
        assert_eq!(draw_pos.x, sel.left() - 50.);
        assert_eq!(draw_pos.y, sel.center().y - 163.);
    }

    #[test]
    fn capture_shape_cycles_forward_and_backward_for_single_and_multi_monitor() {
        // Single-monitor skips AllDisplays
        let mut shape = CaptureShape::Area;
        shape = shape.cycle(false, false);
        assert_eq!(shape, CaptureShape::Window);
        shape = shape.cycle(false, false);
        assert_eq!(shape, CaptureShape::FullScreen);
        shape = shape.cycle(false, false);
        assert_eq!(shape, CaptureShape::Area);

        // Single-monitor reverse (Shift+Tab)
        shape = shape.cycle(false, true);
        assert_eq!(shape, CaptureShape::FullScreen);
        shape = shape.cycle(false, true);
        assert_eq!(shape, CaptureShape::Window);
        shape = shape.cycle(false, true);
        assert_eq!(shape, CaptureShape::Area);

        // Multi-monitor includes AllDisplays
        let mut multi = CaptureShape::Area;
        multi = multi.cycle(true, false);
        assert_eq!(multi, CaptureShape::Window);
        multi = multi.cycle(true, false);
        assert_eq!(multi, CaptureShape::FullScreen);
        multi = multi.cycle(true, false);
        assert_eq!(multi, CaptureShape::AllDisplays);
        multi = multi.cycle(true, false);
        assert_eq!(multi, CaptureShape::Area);

        // Multi-monitor reverse (Shift+Tab)
        multi = multi.cycle(true, true);
        assert_eq!(multi, CaptureShape::AllDisplays);
        multi = multi.cycle(true, true);
        assert_eq!(multi, CaptureShape::FullScreen);
        multi = multi.cycle(true, true);
        assert_eq!(multi, CaptureShape::Window);
        multi = multi.cycle(true, true);
        assert_eq!(multi, CaptureShape::Area);
    }

    #[test]
    fn cycle_for_intent_respects_still_and_excludes_all_displays_for_record() {
        // Still intent delegates to cycle()
        assert_eq!(
            CaptureShape::FullScreen.cycle_for_intent(OverlayIntent::Still, true, false),
            CaptureShape::AllDisplays
        );
        assert_eq!(
            CaptureShape::Area.cycle_for_intent(OverlayIntent::Still, true, true),
            CaptureShape::AllDisplays
        );
        assert_eq!(
            CaptureShape::FullScreen.cycle_for_intent(OverlayIntent::Still, false, false),
            CaptureShape::Area
        );

        // Record intent always skips AllDisplays even on multi-monitor setups
        let mut rec = CaptureShape::Area;
        rec = rec.cycle_for_intent(OverlayIntent::Record, true, false);
        assert_eq!(rec, CaptureShape::Window);
        rec = rec.cycle_for_intent(OverlayIntent::Record, true, false);
        assert_eq!(rec, CaptureShape::FullScreen);
        rec = rec.cycle_for_intent(OverlayIntent::Record, true, false);
        assert_eq!(rec, CaptureShape::Area);

        // Record reverse (Shift+Tab)
        rec = rec.cycle_for_intent(OverlayIntent::Record, true, true);
        assert_eq!(rec, CaptureShape::FullScreen);
        rec = rec.cycle_for_intent(OverlayIntent::Record, true, true);
        assert_eq!(rec, CaptureShape::Window);
        rec = rec.cycle_for_intent(OverlayIntent::Record, true, true);
        assert_eq!(rec, CaptureShape::Area);

        // If somehow starting on AllDisplays in Record mode, wraps safely away from AllDisplays
        assert_eq!(
            CaptureShape::AllDisplays.cycle_for_intent(OverlayIntent::Record, true, false),
            CaptureShape::Area
        );
        assert_eq!(
            CaptureShape::AllDisplays.cycle_for_intent(OverlayIntent::Record, true, true),
            CaptureShape::Window
        );
    }

    #[test]
    fn overlay_chrome_moves_top_bar_low_or_inside_when_selection_overlaps() {
        let mon = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));

        // Normal selection below top bar -> bar stays at top (12px).
        let normal = Rect::from_min_size(Pos2::new(300.0, 120.0), Vec2::new(400.0, 300.0));
        let c = compute_overlay_chrome(Some(normal), mon);
        assert_eq!(c.top, 12.0);
        assert!(!c.low);

        // Selection overlapping top bar with room below -> bar moves to bottom (low = true).
        let high = Rect::from_min_size(Pos2::new(300.0, 10.0), Vec2::new(400.0, 300.0));
        let c_low = compute_overlay_chrome(Some(high), mon);
        assert_eq!(c_low.top, 800.0 - 54.0);
        assert!(c_low.low);

        // Fullscreen / tall selection -> bar tucks inside top of selection.
        let c_full = compute_overlay_chrome(Some(mon), mon);
        assert_eq!(c_full.top, 16.0);
        assert!(!c_full.low);
    }

    #[test]
    fn draw_rail_places_left_outside_inside_or_flat_when_short() {
        let mon = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));
        let v_size = Vec2::new(40.0, 326.0);
        let f_size = Vec2::new(326.0, 40.0);

        let mid = Rect::from_min_size(Pos2::new(200.0, 200.0), Vec2::new(400.0, 300.0));
        let chrome = compute_overlay_chrome(Some(mid), mon);
        let (pos, flat) = compute_draw_rail_pos(mid, v_size, f_size, mon, chrome);
        assert!(!flat);
        assert_eq!(pos.x, 150.0);

        let edge = Rect::from_min_size(Pos2::new(10.0, 200.0), Vec2::new(400.0, 300.0));
        let chrome_edge = compute_overlay_chrome(Some(edge), mon);
        let (pos_edge, flat_edge) = compute_draw_rail_pos(edge, v_size, f_size, mon, chrome_edge);
        assert!(!flat_edge);
        assert_eq!(pos_edge.x, 20.0);

        let short_mon = Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 240.0));
        let short_sel = Rect::from_min_size(Pos2::new(100.0, 80.0), Vec2::new(300.0, 120.0));
        let chrome_short = compute_overlay_chrome(Some(short_sel), short_mon);
        let (_, flat_short) =
            compute_draw_rail_pos(short_sel, v_size, f_size, short_mon, chrome_short);
        assert!(flat_short);
    }

    #[test]
    fn actions_below_pos_clears_left_rail_and_flips_above_near_bottom() {
        let mon = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));
        let bar = Vec2::new(480.0, 40.0);

        let sel = Rect::from_min_size(Pos2::new(10.0, 200.0), Vec2::new(300.0, 200.0));
        let chrome = compute_overlay_chrome(Some(sel), mon);
        let pos = compute_actions_bar_below_pos(sel, bar, mon, chrome, Some(68.0));
        assert_eq!(pos.x, 68.0);
        assert_eq!(pos.y, sel.bottom() + 10.0);

        let bottom_sel = Rect::from_min_size(Pos2::new(400.0, 580.0), Vec2::new(400.0, 200.0));
        let chrome_bot = compute_overlay_chrome(Some(bottom_sel), mon);
        let pos_bot = compute_actions_bar_below_pos(bottom_sel, bar, mon, chrome_bot, None);
        assert_eq!(pos_bot.y, bottom_sel.top() - 36.0 - bar.y);
    }

    #[test]
    fn edge_actions_and_cross_monitor_rail_stay_visible() {
        let mon = Rect::from_min_size(Pos2::ZERO, Vec2::new(1920., 1080.));
        let sel = Rect::from_min_size(Pos2::new(1860., 400.), Vec2::new(60., 100.));
        let chrome = compute_overlay_chrome(Some(sel), mon);
        let vertical = Vec2::new(40., 334.);
        let flat = Vec2::new(334., 40.);
        let rail = Rect::from_min_size(
            compute_draw_rail_pos(sel, vertical, flat, mon, chrome).0,
            vertical,
        );
        let size = Vec2::new(512., 40.);
        let pos = compute_actions_bar_below_pos(sel, size, mon, chrome, Some(rail.right() + 8.));
        let actions = Rect::from_min_size(avoid_draw_rail(pos, size, rail, mon, chrome), size);
        assert!(!rail.expand(4.).intersects(actions));
        assert!(mon.contains_rect(actions));
        let second = mon.translate(mon.size());
        let spanning = Rect::from_min_max(Pos2::new(1800., 900.), Pos2::new(2300., 1600.));
        let chrome = compute_overlay_chrome(Some(spanning), second);
        let (pos, flat_layout) = compute_draw_rail_pos(spanning, vertical, flat, second, chrome);
        assert!(!flat_layout && second.contains_rect(Rect::from_min_size(pos, vertical)));
    }
}
