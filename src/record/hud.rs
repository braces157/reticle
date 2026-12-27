use crate::capture::ScreenRect;
use crate::record::types::{HudSnapshot, RecordControl, RecordPhase};
use crate::snip::toolbar::{
    paint_mic_icon, paint_mic_muted_icon, paint_pause_icon, paint_play_icon, paint_speaker_icon,
    paint_speaker_muted_icon, paint_stop_icon,
};
use crate::ui::theme;
use crate::ui::window;
use egui::{
    Color32, CornerRadius, CursorIcon, FontId, Frame, Id, Margin, Pos2, Rect, Sense, Shadow,
    Stroke, StrokeKind, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const RECORD_HUD_TITLE: &str = "ReticleRecordHud";

const DEFAULT_HUD_SIZE: Vec2 = Vec2::new(307.0, 40.0);
const DISCARD_CONFIRM_TIMEOUT: Duration = Duration::from_secs(3);
const QUICK_DISCARD_THRESHOLD_MS: u64 = 2000;
const HUD_EXCLUDE_TIMEOUT: Duration = Duration::from_millis(1200);
const HUD_CONTROL_HEIGHT: f32 = 32.0;
const HUD_FRAME_MARGIN: i8 = 3;
const HUD_FRAME_STROKE: f32 = 1.0;

const SURFACE_BG: Color32 = theme::BG_WINDOW;
const SURFACE_BORDER: Color32 = theme::BORDER_SUBTLE;
const SEP_COLOR: Color32 = Color32::from_rgba_premultiplied(26, 26, 26, 26); // rgba(255,255,255,.10)
const IB_FG: Color32 = Color32::from_rgb(212, 212, 216); // #d4d4d8
const IB_HOVER_BG: Color32 = theme::BG_OVERLAY_BTN_HOVER;
const IB_ON_BG: Color32 = theme::BG_OVERLAY_BTN_ON;
const IB_ON_HOVER_BG: Color32 = Color32::from_rgba_premultiplied(42, 42, 42, 42);
const IB_DISABLED_FG: Color32 = theme::TEXT_DISABLED;
const SEC_BTN_BG: Color32 = theme::BORDER_HAIRLINE;
const SEC_BTN_HOVER_BG: Color32 = Color32::from_rgba_premultiplied(26, 26, 26, 26); // rgba(255,255,255,.10)
const AMBER_PAUSED: Color32 = theme::WARN_TEXT;
const RECORD_BTN_HOVER: Color32 = Color32::from_rgb(255, 99, 71); // #ff6347
const RECORD_BTN_ACTIVE: Color32 = Color32::from_rgb(230, 66, 37);
const LIVE_PULSE_PERIOD_SECS: f64 = 1.4;

struct HudRuntimeState {
    dwm_styled: bool,
    placed: bool,
    excluded_from_capture: bool,
    revealed: bool,
    permanently_hidden: bool,
    shown_at: Option<Instant>,
    discard_confirm_until: Option<Instant>,
    initial_pos: Pos2,
    initial_phys: ScreenRect,
    anchor: Option<(ScreenRect, ScreenRect)>,
    last_size: Vec2,
    last_scale: f32,
}

/// Floating, capture-excluded (`WDA_EXCLUDEFROMCAPTURE`) recording HUD deferred viewport.
///
/// Created hidden and revealed from the root loop ONLY after `WDA_EXCLUDEFROMCAPTURE` succeeds on
/// our own HUD HWND, so an unexcluded HUD frame can never appear in captured video.
pub struct RecordHudViewport {
    viewport_id: ViewportId,
    active: bool,
    snapshot: Arc<HudSnapshot>,
    ready_flag: Arc<AtomicBool>,
    pending_controls: Arc<Mutex<Vec<RecordControl>>>,
    state: Arc<Mutex<HudRuntimeState>>,
}

impl RecordHudViewport {
    pub fn new(snapshot: Arc<HudSnapshot>) -> Self {
        Self {
            viewport_id: ViewportId::from_hash_of("reticle-record-hud-viewport"),
            active: false,
            snapshot,
            ready_flag: Arc::new(AtomicBool::new(false)),
            pending_controls: Arc::new(Mutex::new(Vec::new())),
            state: Arc::new(Mutex::new(HudRuntimeState {
                dwm_styled: false,
                placed: false,
                excluded_from_capture: false,
                revealed: false,
                permanently_hidden: false,
                shown_at: None,
                discard_confirm_until: None,
                initial_pos: Pos2::new(24.0, 24.0),
                initial_phys: ScreenRect {
                    x: 24,
                    y: 24,
                    width: DEFAULT_HUD_SIZE.x as i32,
                    height: DEFAULT_HUD_SIZE.y as i32,
                },
                anchor: None,
                last_size: DEFAULT_HUD_SIZE,
                last_scale: 0.,
            })),
        }
    }

    /// Shows the HUD hidden until `WDA_EXCLUDEFROMCAPTURE` succeeds and returns a readiness flag
    /// that flips `true` once capture can safely begin without recording the HUD.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        target_bounds: ScreenRect,
        monitor_bounds: ScreenRect,
    ) -> Arc<AtomicBool> {
        let ppp =
            window::sanitize_scale(window::dpi_scale_at_rect(monitor_bounds) * ctx.zoom_factor());
        let initial_pos =
            compute_hud_initial_pos(target_bounds, monitor_bounds, DEFAULT_HUD_SIZE, ppp);
        let initial_phys =
            window::WindowPlacement::from_logical(initial_pos, DEFAULT_HUD_SIZE, ppp).rect_phys;
        self.ready_flag.store(false, Ordering::Release);
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.dwm_styled = false;
            st.placed = false;
            st.excluded_from_capture = false;
            st.revealed = false;
            st.permanently_hidden = false;
            st.shown_at = Some(Instant::now());
            st.discard_confirm_until = None;
            st.initial_pos = initial_pos;
            st.initial_phys = initial_phys;
            st.anchor = Some((target_bounds, monitor_bounds));
            st.last_size = DEFAULT_HUD_SIZE;
            st.last_scale = 0.;
        }
        self.pending_controls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.active = true;
        ctx.request_repaint();
        Arc::clone(&self.ready_flag)
    }

    pub fn hide(&mut self, ctx: &egui::Context) {
        self.active = false;
        self.ready_flag.store(true, Ordering::Release);
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.dwm_styled = false;
            st.placed = false;
            st.excluded_from_capture = false;
            st.revealed = false;
            st.permanently_hidden = false;
            st.shown_at = None;
            st.discard_confirm_until = None;
        }
        self.pending_controls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        ctx.send_viewport_cmd_to(self.viewport_id, ViewportCommand::Close);
        ctx.request_repaint();
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn render_and_drain(&mut self, ctx: &egui::Context) -> Vec<RecordControl> {
        if !self.active {
            return Vec::new();
        }

        // Drive capture exclusion from the root loop so we don't rely on hidden deferred callbacks
        // firing before HWND reveal. Never reveal an unexcluded HUD.
        let (initial_pos, initial_size, visible_now, permanently_hidden) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.revealed && !st.permanently_hidden {
                apply_hud_win32_style(&mut st);
                if st.excluded_from_capture {
                    st.revealed = true;
                    self.ready_flag.store(true, Ordering::Release);
                    ctx.send_viewport_cmd_to(self.viewport_id, ViewportCommand::Visible(true));
                } else if st
                    .shown_at
                    .is_some_and(|t| t.elapsed() >= HUD_EXCLUDE_TIMEOUT)
                {
                    log::warn!(
                        "Could not apply WDA_EXCLUDEFROMCAPTURE to recording HUD; keeping HUD hidden so it is never captured"
                    );
                    st.permanently_hidden = true;
                    self.ready_flag.store(true, Ordering::Release);
                    ctx.send_viewport_cmd_to(self.viewport_id, ViewportCommand::Visible(false));
                } else {
                    // Retry quickly while waiting for the newly created deferred HWND.
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
            }
            (
                st.initial_pos,
                st.last_size,
                st.revealed,
                st.permanently_hidden,
            )
        };

        if permanently_hidden {
            return Vec::new();
        }

        let builder = ViewportBuilder::default()
            .with_title(RECORD_HUD_TITLE)
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false)
            .with_active(false)
            .with_visible(visible_now)
            .with_has_shadow(true)
            .with_position(initial_pos)
            .with_inner_size(initial_size);

        let snapshot = Arc::clone(&self.snapshot);
        let pending_controls = Arc::clone(&self.pending_controls);
        let state = Arc::clone(&self.state);

        ctx.show_viewport_deferred(self.viewport_id, builder, move |ui, _| {
            let vp_ctx = ui.ctx().clone();
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            apply_hud_win32_style(&mut st);

            let vals = snapshot.load();
            let now = Instant::now();
            if st.discard_confirm_until.is_some_and(|until| now >= until) {
                st.discard_confirm_until = None;
            }
            let discard_confirming = st.discard_confirm_until.is_some();

            let mut pushed: Vec<RecordControl> = Vec::new();
            let mut next_discard_confirm = st.discard_confirm_until;

            let frame = hud_frame();
            let frame_overhead = frame.total_margin().sum();

            let panel_resp = egui::CentralPanel::default().frame(frame).show(ui, |ui| {
                let bg_rect = ui.max_rect();
                let drag_resp = ui.interact(
                    bg_rect,
                    Id::unique("reticle-record-hud-drag"),
                    Sense::drag(),
                );

                let mut is_paused_phase = false;
                let inner_resp = ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);

                    let pulse = live_dot_pulse(vp_ctx.input(|i| i.time));

                    match vals.phase {
                        RecordPhase::Countdown => {
                            paint_status_dot(ui, theme::ACCENT_PICK, pulse);
                            hud_status_text(
                                ui,
                                &format!("Starting in {}s", vals.countdown_remaining_secs),
                                FontId::proportional(13.0),
                                theme::TEXT_PRIMARY,
                                6.0,
                                6.0,
                            );
                            hud_divider(ui);
                            if hud_text_btn(ui, "Cancel", false, "Cancel recording") {
                                pushed.push(RecordControl::Discard);
                            }
                        }
                        RecordPhase::Starting => {
                            paint_status_dot(ui, theme::ACCENT_PICK, pulse);
                            hud_status_text(
                                ui,
                                "Starting…",
                                FontId::proportional(13.0),
                                theme::TEXT_PRIMARY,
                                6.0,
                                6.0,
                            );
                            hud_divider(ui);
                            if hud_text_btn(ui, "Cancel", false, "Cancel recording") {
                                pushed.push(RecordControl::Discard);
                            }
                        }
                        RecordPhase::Recording | RecordPhase::Paused => {
                            let is_paused = vals.phase == RecordPhase::Paused;
                            is_paused_phase = is_paused;
                            let (dot_col, dot_alpha) = if is_paused {
                                (AMBER_PAUSED, 1.0)
                            } else {
                                (theme::ACCENT_PICK, pulse)
                            };
                            paint_status_dot(ui, dot_col, dot_alpha);

                            let timer_text = format_elapsed_mm_ss(vals.elapsed_ms);
                            hud_status_text(
                                ui,
                                &timer_text,
                                FontId::monospace(13.0),
                                if is_paused {
                                    AMBER_PAUSED
                                } else {
                                    theme::TEXT_PRIMARY
                                },
                                6.0,
                                6.0,
                            );
                            if is_paused {
                                hud_status_text(
                                    ui,
                                    "Paused",
                                    FontId::proportional(12.0),
                                    AMBER_PAUSED,
                                    0.0,
                                    6.0,
                                );
                            }

                            hud_divider(ui);

                            if hud_icon_btn(
                                ui,
                                true,
                                false,
                                if is_paused { "Resume" } else { "Pause" },
                                if is_paused {
                                    paint_play_icon
                                } else {
                                    paint_pause_icon
                                },
                            ) {
                                pushed.push(RecordControl::TogglePause);
                            }

                            let sys_live = vals.system_audio_available && !vals.system_audio_muted;
                            if hud_icon_btn(
                                ui,
                                vals.system_audio_available,
                                sys_live,
                                if !vals.system_audio_available {
                                    "System audio unavailable"
                                } else if vals.system_audio_muted {
                                    "System audio: off"
                                } else {
                                    "System audio: on"
                                },
                                if sys_live {
                                    paint_speaker_icon
                                } else {
                                    paint_speaker_muted_icon
                                },
                            ) {
                                pushed.push(RecordControl::ToggleSystemMute);
                            }

                            let mic_live = vals.mic_available && !vals.mic_muted;
                            if hud_icon_btn(
                                ui,
                                vals.mic_available,
                                mic_live,
                                if !vals.mic_available {
                                    "Microphone unavailable"
                                } else if vals.mic_muted {
                                    "Microphone: off"
                                } else {
                                    "Microphone: on"
                                },
                                if mic_live {
                                    paint_mic_icon
                                } else {
                                    paint_mic_muted_icon
                                },
                            ) {
                                pushed.push(RecordControl::ToggleMicMute);
                            }

                            hud_divider(ui);

                            if hud_stop_btn(ui, "Stop and save") {
                                pushed.push(RecordControl::Stop);
                            }

                            if discard_confirming {
                                if hud_text_btn(
                                    ui,
                                    "Discard?",
                                    true,
                                    "Click again to discard this recording",
                                ) {
                                    next_discard_confirm = None;
                                    pushed.push(RecordControl::Discard);
                                }
                            } else if hud_icon_btn(
                                ui,
                                true,
                                false,
                                "Discard recording",
                                paint_trash_icon,
                            ) {
                                if vals.elapsed_ms < QUICK_DISCARD_THRESHOLD_MS {
                                    pushed.push(RecordControl::Discard);
                                } else {
                                    next_discard_confirm =
                                        Some(Instant::now() + DISCARD_CONFIRM_TIMEOUT);
                                }
                            }
                        }
                        RecordPhase::Finalizing => {
                            paint_status_dot(ui, theme::TEXT_TERTIARY, pulse);
                            hud_status_text(
                                ui,
                                "Saving…",
                                FontId::proportional(13.0),
                                theme::TEXT_SECONDARY,
                                6.0,
                                8.0,
                            );
                        }
                        RecordPhase::Idle => {}
                    }
                    ui.min_rect().size()
                });

                if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                    st.anchor = None;
                    vp_ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }

                (inner_resp.inner + frame_overhead, is_paused_phase)
            });

            st.discard_confirm_until = next_discard_confirm;

            let (content_with_frame, is_paused_phase) = panel_resp.inner;
            let desired = Vec2::new(
                content_with_frame.x.max(110.0).ceil(),
                content_with_frame
                    .y
                    .max(HUD_CONTROL_HEIGHT + frame_overhead.y)
                    .ceil(),
            );
            let scale = vp_ctx.pixels_per_point();
            if (scale - st.last_scale).abs() > 0.001
                || (desired.x - st.last_size.x).abs() >= 1.0
                || (desired.y - st.last_size.y).abs() >= 1.0
            {
                let positioned = if let Some((target, monitor)) = st.anchor {
                    Some(compute_hud_initial_pos(target, monitor, desired, scale))
                } else {
                    vp_ctx.input(|i| i.viewport().outer_rect).and_then(|r| {
                        let point = r.center() * scale;
                        let (work, _) = window::work_area_at(windows::Win32::Foundation::POINT {
                            x: point.x.round() as i32,
                            y: point.y.round() as i32,
                        })?;
                        Some(clamp_dragged_hud(r.min, desired, work / scale))
                    })
                };
                if let Some(position) = positioned {
                    st.initial_pos = position;
                    vp_ctx.send_viewport_cmd(ViewportCommand::OuterPosition(position));
                }
                st.last_scale = scale;
                st.last_size = desired;
                vp_ctx.send_viewport_cmd(ViewportCommand::InnerSize(desired));
            }

            if !pushed.is_empty() {
                pending_controls
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend(pushed);
                vp_ctx.request_repaint_of(ViewportId::ROOT);
            }

            let base_delay = if is_paused_phase {
                Duration::from_millis(250)
            } else {
                Duration::from_millis(50)
            };
            let repaint_delay = next_discard_confirm
                .map(|until| {
                    until
                        .saturating_duration_since(Instant::now())
                        .min(base_delay)
                        .max(Duration::from_millis(16))
                })
                .unwrap_or(base_delay);
            vp_ctx.request_repaint_after(repaint_delay);
        });

        let mut queued = self
            .pending_controls
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *queued)
    }
}

pub(crate) fn hud_frame() -> Frame {
    Frame::new()
        .fill(SURFACE_BG)
        .stroke(Stroke::new(HUD_FRAME_STROKE, SURFACE_BORDER))
        .corner_radius(CornerRadius::same(theme::RADIUS_LG))
        .inner_margin(Margin::same(HUD_FRAME_MARGIN))
        .shadow(Shadow::NONE)
}

fn live_dot_pulse(time_secs: f64) -> f32 {
    let phase = (time_secs / LIVE_PULSE_PERIOD_SECS * std::f64::consts::TAU).cos() as f32;
    0.675 + 0.325 * phase
}

fn apply_hud_win32_style(st: &mut HudRuntimeState) {
    if !st.dwm_styled && window::apply_tool_window_dwm_styling(RECORD_HUD_TITLE) {
        st.dwm_styled = true;
    }
    if !st.placed && window::place_window_phys(RECORD_HUD_TITLE, st.initial_phys, true).is_some() {
        st.placed = true;
    }
    if !st.excluded_from_capture && window::exclude_window_from_capture(RECORD_HUD_TITLE) {
        st.excluded_from_capture = true;
    }
}

pub(crate) fn paint_status_dot(ui: &mut egui::Ui, color: Color32, alpha_factor: f32) {
    // Matches `.live`: 8px dot with `margin: 0 2px 0 10px`
    let (rect, _) = ui.allocate_exact_size(Vec2::new(20.0, HUD_CONTROL_HEIGHT), Sense::hover());
    let a = (alpha_factor.clamp(0.35, 1.0) * 255.0).round() as u8;
    let c = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a);
    ui.painter()
        .circle_filled(Pos2::new(rect.left() + 14.0, rect.center().y), 4.0, c);
}

pub(crate) fn hud_status_text(
    ui: &mut egui::Ui,
    text: &str,
    font: FontId,
    color: Color32,
    pad_left: f32,
    pad_right: f32,
) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, Color32::PLACEHOLDER);
    let width = pad_left + galley.size().x + pad_right;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, HUD_CONTROL_HEIGHT), Sense::hover());
    ui.painter().galley(
        Pos2::new(
            rect.left() + pad_left,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
}

pub(crate) fn hud_divider(ui: &mut egui::Ui) {
    // Matches `.sep`: 1px wide, 18px tall, `margin: 0 4px`
    let (rect, _) = ui.allocate_exact_size(Vec2::new(9.0, HUD_CONTROL_HEIGHT), Sense::hover());
    let cy = rect.center().y;
    ui.painter().line_segment(
        [
            Pos2::new(rect.center().x, cy - 9.0),
            Pos2::new(rect.center().x, cy + 9.0),
        ],
        Stroke::new(1.0, SEP_COLOR),
    );
}

fn paint_trash_icon(p: &egui::Painter, c: Pos2, fg: Color32) {
    // Matches Lucide trash path from preview: M3 6h18 / M19 6v14a2.. / M8 6V4.. / M10 11v6 / M14 11v6
    let s = Stroke::new(1.4, fg);
    let scale = 15.0 / 24.0;
    let pt = |x: f32, y: f32| Pos2::new(c.x + (x - 12.0) * scale, c.y + (y - 12.0) * scale);

    // Lid line
    p.line_segment([pt(4.0, 6.0), pt(20.0, 6.0)], s);
    // Handle
    p.line_segment([pt(9.0, 6.0), pt(9.0, 3.6)], s);
    p.line_segment([pt(9.0, 3.6), pt(15.0, 3.6)], s);
    p.line_segment([pt(15.0, 3.6), pt(15.0, 6.0)], s);
    // Body
    let body = Rect::from_min_max(pt(6.4, 6.0), pt(17.6, 20.0));
    p.rect_stroke(body, CornerRadius::same(2), s, StrokeKind::Middle);
    // Inner bars
    p.line_segment([pt(10.0, 10.5), pt(10.0, 16.0)], s);
    p.line_segment([pt(14.0, 10.5), pt(14.0, 16.0)], s);
}

fn hud_icon_btn(
    ui: &mut egui::Ui,
    enabled: bool,
    active: bool,
    tooltip: &str,
    paint_icon: fn(&egui::Painter, Pos2, Color32),
) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(HUD_CONTROL_HEIGHT), sense);
    let hovered = enabled && resp.hovered();
    let p = ui.painter();

    let (bg, fg) = if !enabled {
        (Color32::TRANSPARENT, IB_DISABLED_FG)
    } else if active {
        (
            if hovered { IB_ON_HOVER_BG } else { IB_ON_BG },
            Color32::WHITE,
        )
    } else if hovered {
        (IB_HOVER_BG, Color32::WHITE)
    } else {
        (Color32::TRANSPARENT, IB_FG)
    };

    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), bg);
    }
    paint_icon(p, rect.center(), fg);

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip).clicked() && enabled
}

pub(crate) fn hud_text_btn(ui: &mut egui::Ui, label: &str, danger: bool, tooltip: &str) -> bool {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(12.5),
        Color32::PLACEHOLDER,
    );
    let pad_x = 12.0;
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(galley.size().x + pad_x * 2.0, HUD_CONTROL_HEIGHT),
        Sense::click(),
    );
    let hovered = resp.hovered();
    let p = ui.painter();

    let (bg, border, fg) = if danger {
        (
            Color32::from_rgba_unmultiplied(255, 77, 46, if hovered { 88 } else { 58 }),
            Some(Color32::from_rgba_unmultiplied(255, 77, 46, 180)),
            Color32::WHITE,
        )
    } else if hovered {
        (SEC_BTN_HOVER_BG, Some(SURFACE_BORDER), Color32::WHITE)
    } else {
        (SEC_BTN_BG, Some(SURFACE_BORDER), theme::TEXT_SECONDARY)
    };
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), bg);
    if let Some(b) = border {
        p.rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS_MD),
            Stroke::new(1.0, b),
            StrokeKind::Inside,
        );
    }
    p.galley(
        Pos2::new(rect.left() + pad_x, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip).clicked()
}

pub(crate) fn hud_stop_btn(ui: &mut egui::Ui, tooltip: &str) -> bool {
    let galley = ui.painter().layout_no_wrap(
        "Stop".to_string(),
        FontId::proportional(13.0),
        Color32::PLACEHOLDER,
    );
    let pad_x = 12.0;
    let icon_w = 10.0;
    let gap = 6.0;
    let width = pad_x * 2.0 + icon_w + gap + galley.size().x;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, HUD_CONTROL_HEIGHT), Sense::click());
    let hovered = resp.hovered();
    let down = resp.is_pointer_button_down_on();

    let bg = if down {
        RECORD_BTN_ACTIVE
    } else if hovered {
        RECORD_BTN_HOVER
    } else {
        theme::ACCENT_PICK
    };

    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS_MD), bg);
    paint_stop_icon(
        p,
        Pos2::new(rect.left() + pad_x + icon_w * 0.5, rect.center().y),
        Color32::WHITE,
    );
    p.galley(
        Pos2::new(
            rect.left() + pad_x + icon_w + gap,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        Color32::WHITE,
    );

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip).clicked()
}

fn clamp_dragged_hud(position: Pos2, size: Vec2, work: Rect) -> Pos2 {
    let area = work.shrink(8.);
    position.clamp(area.min, (area.max - size).max(area.min))
}

#[test]
fn dragged_hud_stays_in_work_area_when_pause_or_discard_expands_it() {
    let work = Rect::from_min_size(Pos2::new(-1920., 0.), Vec2::new(1920., 1040.)) / 1.5;
    for width in [352., 390.] {
        let size = Vec2::new(width, 40.);
        let pos = clamp_dragged_hud(Pos2::new(-309., 665.), size, work);
        assert!(
            work.shrink(7.)
                .contains_rect(Rect::from_min_size(pos, size))
        );
        assert_eq!(
            clamp_dragged_hud(Pos2::new(-650., 70.), size, work),
            Pos2::new(-650., 70.)
        );
    }
}

/// Computes the initial logical position of the floating HUD:
/// 1) Centered horizontally, 16px above `target_bounds` if it fits inside `monitor_bounds`,
/// 2) Else 16px below `target_bounds` if it fits inside `monitor_bounds`,
/// 3) Else top-center of `monitor_bounds`.
pub fn compute_hud_initial_pos(
    target_bounds: ScreenRect,
    monitor_bounds: ScreenRect,
    hud_size: Vec2,
    ppp: f32,
) -> Pos2 {
    let scale = window::sanitize_scale(ppp);
    let target_log = Rect::from_min_size(
        Pos2::new(
            target_bounds.x as f32 / scale,
            target_bounds.y as f32 / scale,
        ),
        Vec2::new(
            target_bounds.width as f32 / scale,
            target_bounds.height as f32 / scale,
        ),
    );
    let mon_log = Rect::from_min_size(
        Pos2::new(
            monitor_bounds.x as f32 / scale,
            monitor_bounds.y as f32 / scale,
        ),
        Vec2::new(
            monitor_bounds.width as f32 / scale,
            monitor_bounds.height as f32 / scale,
        ),
    );

    let margin = 8.0;
    let gap = 16.0;
    let min_x = mon_log.left() + margin;
    let max_x = (mon_log.right() - hud_size.x - margin).max(min_x);
    let x = (target_log.center().x - hud_size.x * 0.5).clamp(min_x, max_x);

    let above_y = target_log.top() - gap - hud_size.y;
    let below_y = target_log.bottom() + gap;
    let y = if above_y >= mon_log.top() + margin {
        above_y
    } else if below_y + hud_size.y <= mon_log.bottom() - margin {
        below_y
    } else {
        (mon_log.top() + gap)
            .min((mon_log.bottom() - hud_size.y - margin).max(mon_log.top() + margin))
    };

    Pos2::new(x, y)
}

pub fn format_elapsed_mm_ss(elapsed_ms: u64) -> String {
    let total_secs = elapsed_ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins:02}:{secs:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_elapsed_formats_minutes_and_seconds() {
        assert_eq!(format_elapsed_mm_ss(0), "00:00");
        assert_eq!(format_elapsed_mm_ss(999), "00:00");
        assert_eq!(format_elapsed_mm_ss(59_999), "00:59");
        assert_eq!(format_elapsed_mm_ss(65_000), "01:05");
        assert_eq!(format_elapsed_mm_ss(3_600_000), "60:00");
    }

    #[test]
    fn compute_hud_initial_pos_places_above_below_or_top_center() {
        let mon = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let hud = Vec2::new(280.0, 44.0);

        // Centered target with plenty of room above -> 16px above
        let mid = ScreenRect {
            x: 400,
            y: 300,
            width: 600,
            height: 400,
        };
        let above = compute_hud_initial_pos(mid, mon, hud, 1.0);
        assert_eq!(above.x, 700.0 - 140.0);
        assert_eq!(above.y, 300.0 - 16.0 - 44.0);

        // Near top edge -> flips 16px below
        let top = ScreenRect {
            x: 400,
            y: 10,
            width: 600,
            height: 300,
        };
        let below = compute_hud_initial_pos(top, mon, hud, 1.0);
        assert_eq!(below.y, 310.0 + 16.0);

        // Fullscreen target -> top-center inside monitor
        let full = compute_hud_initial_pos(mon, mon, hud, 1.0);
        assert_eq!(full.x, (1920.0 - 280.0) * 0.5);
        assert_eq!(full.y, 16.0);
    }

    #[test]
    fn live_dot_pulse_matches_preview_opacity_range_and_period() {
        assert!((live_dot_pulse(0.0) - 1.0).abs() < 1e-4);
        assert!((live_dot_pulse(LIVE_PULSE_PERIOD_SECS * 0.5) - 0.35).abs() < 1e-4);
        assert!((live_dot_pulse(LIVE_PULSE_PERIOD_SECS) - 1.0).abs() < 1e-4);
        for i in 0..20 {
            let v = live_dot_pulse(i as f64 * 0.1);
            assert!((0.35..=1.0).contains(&v), "pulse out of range: {v}");
        }
    }
}
