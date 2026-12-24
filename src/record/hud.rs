use crate::capture::ScreenRect;
use crate::record::types::{HudSnapshot, RecordControl, RecordPhase};
use crate::snip::toolbar::{
    paint_close_icon, paint_mic_icon, paint_mic_muted_icon, paint_pause_icon, paint_play_icon,
    paint_speaker_icon, paint_speaker_muted_icon, paint_stop_icon,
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

const DEFAULT_HUD_SIZE: Vec2 = Vec2::new(280.0, 44.0);
const DISCARD_CONFIRM_TIMEOUT: Duration = Duration::from_secs(3);
const QUICK_DISCARD_THRESHOLD_MS: u64 = 2000;
const HUD_EXCLUDE_TIMEOUT: Duration = Duration::from_millis(1200);

struct HudRuntimeState {
    dwm_styled: bool,
    excluded_from_capture: bool,
    revealed: bool,
    permanently_hidden: bool,
    shown_at: Option<Instant>,
    discard_confirm_until: Option<Instant>,
    initial_pos: Pos2,
    last_size: Vec2,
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
                excluded_from_capture: false,
                revealed: false,
                permanently_hidden: false,
                shown_at: None,
                discard_confirm_until: None,
                initial_pos: Pos2::new(24.0, 24.0),
                last_size: DEFAULT_HUD_SIZE,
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
        let ppp = ctx.pixels_per_point().max(1.0);
        let initial_pos =
            compute_hud_initial_pos(target_bounds, monitor_bounds, DEFAULT_HUD_SIZE, ppp);
        self.ready_flag.store(false, Ordering::Release);
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.dwm_styled = false;
            st.excluded_from_capture = false;
            st.revealed = false;
            st.permanently_hidden = false;
            st.shown_at = Some(Instant::now());
            st.discard_confirm_until = None;
            st.initial_pos = initial_pos;
            st.last_size = DEFAULT_HUD_SIZE;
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
            (st.initial_pos, st.last_size, st.revealed, st.permanently_hidden)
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
            if st
                .discard_confirm_until
                .is_some_and(|until| now >= until)
            {
                st.discard_confirm_until = None;
            }
            let discard_confirming = st.discard_confirm_until.is_some();

            let mut pushed: Vec<RecordControl> = Vec::new();
            let mut next_discard_confirm = st.discard_confirm_until;

            let panel_resp = egui::CentralPanel::default()
                .frame(hud_frame())
                .show(ui, |ui| {
                    let bg_rect = ui.max_rect();
                    let drag_resp = ui.interact(
                        bg_rect,
                        Id::unique("reticle-record-hud-drag"),
                        Sense::drag(),
                    );

                    let inner_resp = ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(5.0, 0.0);

                        let pulse =
                            0.55 + 0.45 * ((vp_ctx.input(|i| i.time) * 5.0).sin() as f32);

                        match vals.phase {
                            RecordPhase::Countdown => {
                                paint_status_dot(ui, theme::ACCENT_PICK, pulse);
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Starting in {}s",
                                        vals.countdown_remaining_secs
                                    ))
                                    .size(12.5)
                                    .color(theme::TEXT_PRIMARY),
                                );
                                hud_divider(ui);
                                if hud_text_btn(ui, "Cancel", false, "Cancel recording") {
                                    pushed.push(RecordControl::Discard);
                                }
                            }
                            RecordPhase::Starting => {
                                paint_status_dot(ui, theme::ACCENT_PICK, pulse);
                                ui.label(
                                    egui::RichText::new("Starting…")
                                        .size(12.5)
                                        .color(theme::TEXT_PRIMARY),
                                );
                                hud_divider(ui);
                                if hud_text_btn(ui, "Cancel", false, "Cancel recording") {
                                    pushed.push(RecordControl::Discard);
                                }
                            }
                            RecordPhase::Recording | RecordPhase::Paused => {
                                let is_paused = vals.phase == RecordPhase::Paused;
                                let (dot_col, dot_alpha) = if is_paused {
                                    (theme::WARN_TEXT, 1.0)
                                } else {
                                    (theme::ACCENT_PICK, pulse)
                                };
                                paint_status_dot(ui, dot_col, dot_alpha);

                                let timer_text = format_elapsed_mm_ss(vals.elapsed_ms);
                                ui.label(
                                    egui::RichText::new(timer_text)
                                        .font(FontId::monospace(12.5))
                                        .color(if is_paused {
                                            theme::WARN_TEXT
                                        } else {
                                            theme::TEXT_PRIMARY
                                        }),
                                );

                                hud_divider(ui);

                                if hud_icon_btn(
                                    ui,
                                    true,
                                    false,
                                    if is_paused {
                                        "Resume recording"
                                    } else {
                                        "Pause recording"
                                    },
                                    if is_paused {
                                        paint_play_icon
                                    } else {
                                        paint_pause_icon
                                    },
                                ) {
                                    pushed.push(RecordControl::TogglePause);
                                }

                                let sys_live =
                                    vals.system_audio_available && !vals.system_audio_muted;
                                if hud_icon_btn(
                                    ui,
                                    vals.system_audio_available,
                                    false,
                                    if !vals.system_audio_available {
                                        "System audio unavailable"
                                    } else if vals.system_audio_muted {
                                        "Unmute system audio"
                                    } else {
                                        "Mute system audio"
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
                                        "Unmute microphone"
                                    } else {
                                        "Mute microphone"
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

                                if hud_stop_btn(ui) {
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
                                    paint_close_icon,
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
                                ui.label(
                                    egui::RichText::new("Saving…")
                                        .size(12.5)
                                        .color(theme::TEXT_SECONDARY),
                                );
                            }
                            RecordPhase::Idle => {}
                        }
                        ui.min_rect().size()
                    });

                    if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                        vp_ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }

                    // Return tight content size + frame horizontal/vertical margins (8+8=16, 6+6=12) + 2px stroke
                    inner_resp.inner + Vec2::new(18.0, 14.0)
                });

            st.discard_confirm_until = next_discard_confirm;

            let desired = Vec2::new(
                panel_resp.inner.x.max(120.0).ceil(),
                panel_resp.inner.y.max(40.0).ceil(),
            );
            if (desired - st.last_size).length_sq() > 2.0 {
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

            vp_ctx.request_repaint_after(Duration::from_millis(250));
        });

        let mut queued = self
            .pending_controls
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *queued)
    }
}

fn hud_frame() -> Frame {
    Frame::new()
        .fill(theme::BG_OVERLAY_BAR)
        .stroke(Stroke::new(1.0, theme::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(theme::RADIUS_LG))
        .inner_margin(Margin::symmetric(8, 6))
        .shadow(Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(150),
        })
}

fn apply_hud_win32_style(st: &mut HudRuntimeState) {
    if !st.dwm_styled && window::apply_tool_window_dwm_styling(RECORD_HUD_TITLE) {
        st.dwm_styled = true;
    }
    if !st.excluded_from_capture && window::exclude_window_from_capture(RECORD_HUD_TITLE) {
        st.excluded_from_capture = true;
    }
}

fn paint_status_dot(ui: &mut egui::Ui, color: Color32, alpha_factor: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), Sense::hover());
    let a = (alpha_factor.clamp(0.25, 1.0) * 255.0).round() as u8;
    let c = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a);
    ui.painter().circle_filled(rect.center(), 4.2, c);
}

fn hud_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(5.0, 18.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.center().x, rect.top()),
            Pos2::new(rect.center().x, rect.bottom()),
        ],
        Stroke::new(1.0, theme::BORDER_SUBTLE),
    );
}

fn hud_icon_btn(
    ui: &mut egui::Ui,
    enabled: bool,
    vermilion_tint: bool,
    tooltip: &str,
    paint_icon: fn(&egui::Painter, Pos2, Color32),
) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), sense);
    let hovered = enabled && resp.hovered();
    let p = ui.painter();

    let (bg, border, fg) = if !enabled {
        (Color32::TRANSPARENT, None, theme::TEXT_DISABLED)
    } else if vermilion_tint {
        (
            Color32::from_rgba_unmultiplied(255, 77, 46, if hovered { 62 } else { 44 }),
            Some(Color32::from_rgba_unmultiplied(255, 77, 46, 165)),
            Color32::WHITE,
        )
    } else if hovered {
        (theme::BG_OVERLAY_BTN_ON, None, Color32::WHITE)
    } else {
        (Color32::TRANSPARENT, None, theme::TEXT_SECONDARY)
    };

    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(theme::RADIUS_SM), bg);
    }
    if let Some(b) = border {
        p.rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS_SM),
            Stroke::new(1.0, b),
            StrokeKind::Inside,
        );
    }
    paint_icon(p, rect.center(), fg);

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip).clicked() && enabled
}

fn hud_text_btn(ui: &mut egui::Ui, label: &str, danger: bool, tooltip: &str) -> bool {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(11.5), Color32::PLACEHOLDER);
    let pad_x = 9.0;
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + pad_x * 2.0, 28.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();

    let (bg, border, fg) = if danger {
        (
            Color32::from_rgba_unmultiplied(255, 77, 46, if hovered { 88 } else { 58 }),
            Some(Color32::from_rgba_unmultiplied(255, 77, 46, 180)),
            Color32::WHITE,
        )
    } else if hovered {
        (theme::BG_OVERLAY_BTN_ON, Some(theme::BORDER_SUBTLE), Color32::WHITE)
    } else {
        (theme::BG_PILL, Some(theme::BORDER_HAIRLINE), theme::TEXT_SECONDARY)
    };
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS_SM), bg);
    if let Some(b) = border {
        p.rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS_SM),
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

fn hud_stop_btn(ui: &mut egui::Ui) -> bool {
    let galley = ui
        .painter()
        .layout_no_wrap("Stop".to_string(), FontId::proportional(12.0), Color32::PLACEHOLDER);
    let pad_x = 10.0;
    let icon_w = 10.0;
    let gap = 6.0;
    let width = pad_x * 2.0 + icon_w + gap + galley.size().x;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    let hovered = resp.hovered();
    let down = resp.is_pointer_button_down_on();

    let bg = if down {
        theme::CTA_FILL_ACTIVE
    } else if hovered {
        theme::CTA_FILL_HOVER
    } else {
        theme::CTA_FILL
    };
    let fg = theme::CTA_INK;

    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS_SM), bg);
    paint_stop_icon(
        p,
        Pos2::new(rect.left() + pad_x + icon_w * 0.5, rect.center().y),
        theme::ACCENT_PICK,
    );
    p.galley(
        Pos2::new(
            rect.left() + pad_x + icon_w + gap,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        fg,
    );

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text("Stop & save recording").clicked()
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
    let scale = ppp.max(1.0);
    let target_log = Rect::from_min_size(
        Pos2::new(target_bounds.x as f32 / scale, target_bounds.y as f32 / scale),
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
        (mon_log.top() + gap).min((mon_log.bottom() - hud_size.y - margin).max(mon_log.top() + margin))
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
}
