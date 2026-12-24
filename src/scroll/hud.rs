//! Floating pill that shows progress and stops a scrolling capture. It must never appear in the
//! capture, so it is revealed only once excluded from capture, or when it sits clear of the
//! selection anyway.

use super::{ScrollRequest, ScrollStatus};
use crate::record::hud::{
    compute_hud_initial_pos, hud_divider, hud_frame, hud_status_text, hud_stop_btn, hud_text_btn,
    paint_status_dot,
};
use crate::ui::theme;
use crate::ui::window;
use egui::{FontId, Pos2, Rect, Vec2, ViewportBuilder, ViewportCommand, ViewportId};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const SCROLL_HUD_TITLE: &str = "ReticleScrollHud";

const HUD_SIZE: Vec2 = Vec2::new(330.0, 40.0);
const EXCLUDE_TIMEOUT: Duration = Duration::from_millis(1200);

struct Shown {
    status: Arc<ScrollStatus>,
    position: Pos2,
    /// Whether the pill lies outside the captured region.
    clear_of_region: bool,
    since: Instant,
    styled: bool,
    excluded: bool,
    revealed: bool,
}

#[derive(Default)]
pub struct ScrollHud {
    shown: Option<Shown>,
}

fn viewport_id() -> ViewportId {
    ViewportId::from_hash_of("reticle-scroll-hud-viewport")
}

impl ScrollHud {
    pub fn show(&mut self, ctx: &egui::Context, request: ScrollRequest, status: Arc<ScrollStatus>) {
        let ppp = ctx.pixels_per_point().max(1.0);
        let position = compute_hud_initial_pos(request.region, request.monitor, HUD_SIZE, ppp);
        let pill = Rect::from_min_size(position, HUD_SIZE) * ppp;
        let region = Rect::from_min_size(
            Pos2::new(request.region.x as f32, request.region.y as f32),
            Vec2::new(request.region.width as f32, request.region.height as f32),
        );
        self.shown = Some(Shown {
            status,
            position,
            clear_of_region: !pill.intersects(region),
            since: Instant::now(),
            styled: false,
            excluded: false,
            revealed: false,
        });
        ctx.request_repaint();
    }

    pub fn hide(&mut self, ctx: &egui::Context) {
        if self.shown.take().is_some() {
            ctx.send_viewport_cmd_to(viewport_id(), ViewportCommand::Close);
            ctx.request_repaint();
        }
    }

    /// Call every root frame while a capture runs.
    pub fn render(&mut self, ctx: &egui::Context) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        if !shown.revealed {
            shown.styled = shown.styled || window::apply_tool_window_dwm_styling(SCROLL_HUD_TITLE);
            shown.excluded =
                shown.excluded || window::exclude_window_from_capture(SCROLL_HUD_TITLE);
            let waited = shown.since.elapsed() >= EXCLUDE_TIMEOUT;
            if shown.excluded || (waited && shown.clear_of_region) {
                shown.revealed = true;
                ctx.send_viewport_cmd_to(viewport_id(), ViewportCommand::Visible(true));
            } else if !waited {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }

        let builder = ViewportBuilder::default()
            .with_title(SCROLL_HUD_TITLE)
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false)
            .with_active(false)
            .with_visible(shown.revealed)
            .with_position(shown.position)
            .with_inner_size(HUD_SIZE);
        let status = Arc::clone(&shown.status);

        ctx.show_viewport_deferred(viewport_id(), builder, move |ui, _| {
            pill(ui, &status);
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        });
    }
}

/// The pill itself. Returns the width its content needed and the width it had.
fn pill(ui: &mut egui::Ui, status: &ScrollStatus) -> (f32, f32) {
    let (rows, paused) = status.progress();
    egui::CentralPanel::default()
        .frame(hud_frame())
        .show(ui, |ui| {
            let available = ui.available_width();
            let row = ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
                let (dot, label) = if paused {
                    (theme::WARN_TEXT, "Paused · pointer outside".to_string())
                } else {
                    (theme::ACCENT_PICK, format!("Scrolling · {rows} px"))
                };
                paint_status_dot(ui, dot, 1.0);
                let font = FontId::proportional(13.0);
                hud_status_text(ui, &label, font, theme::TEXT_PRIMARY, 6.0, 6.0);
                hud_divider(ui);
                if hud_stop_btn(ui, "Stop and keep the capture (Esc)") {
                    status.finish();
                }
                if hud_text_btn(ui, "Cancel", false, "Discard the capture") {
                    status.cancel();
                }
            });
            (row.response.rect.width(), available)
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pill_fits_its_window_in_every_state() {
        let ctx = egui::Context::default();
        theme::apply_theme(&ctx);
        let status = ScrollStatus::default();
        for (rows, paused) in [(super::super::engine::MAX_ROWS, false), (0, true)] {
            status.report(rows, paused);
            // Fonts load on the first frame, so measure the second.
            let mut widths = (0.0, 0.0);
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, HUD_SIZE)),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| widths = pill(ui, &status));
                out.textures_delta.clear();
            }
            let (used, available) = widths;
            eprintln!("paused={paused}: {used} of {available}");
            assert!(used > 100.0 && used <= available, "{used} of {available}");
        }
    }
}
