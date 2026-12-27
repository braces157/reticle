//! The panel beside a scrolling capture: a preview of the image being built, its length and the
//! stop buttons. It also owns the frame around the selection. The panel must never appear in the
//! capture, so it is revealed only once excluded from capture, or when it sits clear of the
//! selection anyway.

use super::frame::RegionFrame;
use super::{ScrollRequest, ScrollStatus};
use crate::record::hud::{
    hud_divider, hud_frame, hud_status_text, hud_stop_btn, hud_text_btn, paint_status_dot,
};
use crate::ui::theme;
use crate::ui::window;
use egui::{
    Align2, Color32, FontId, Pos2, Rect, Sense, TextureHandle, TextureOptions, Vec2,
    ViewportBuilder, ViewportCommand, ViewportId,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::POINT;

pub const SCROLL_HUD_TITLE: &str = "ReticleScrollHud";

const PANEL_WIDTH: f32 = 250.0;
/// Panel height on top of the preview.
const CHROME_HEIGHT: f32 = 72.0;
const HINT_HEIGHT: f32 = 18.0;
const ROW_HEIGHT: f32 = 32.0;
const PREVIEW_BG: Color32 = Color32::from_rgb(10, 10, 12);
const EXCLUDE_TIMEOUT: Duration = Duration::from_millis(1200);

/// The preview texture and the version of the image in it.
type PreviewSlot = Mutex<Option<(u64, TextureHandle)>>;

struct Shown {
    status: Arc<ScrollStatus>,
    frame: RegionFrame,
    preview: Arc<PreviewSlot>,
    /// Top-left corner in physical pixels.
    origin: Pos2,
    /// In logical points.
    size: Vec2,
    scale: f32,
    /// Whether the panel lies outside the captured region.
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

/// The preview is about as tall as the selection, within reason.
fn panel_size(region_height: f32) -> Vec2 {
    Vec2::new(
        PANEL_WIDTH,
        region_height.clamp(160.0, 340.0) + CHROME_HEIGHT,
    )
}

/// Beside the selection if there is room, else below or above it, else in its top-right corner.
/// Everything is in physical pixels.
fn place(region: Rect, work: Rect, size: Vec2, gap: f32) -> Pos2 {
    let x_within = |x: f32| x.clamp(work.left(), (work.right() - size.x).max(work.left()));
    let y_within = |y: f32| y.clamp(work.top(), (work.bottom() - size.y).max(work.top()));
    let centred_x = x_within(region.center().x - size.x * 0.5);
    if region.right() + gap + size.x <= work.right() {
        Pos2::new(region.right() + gap, y_within(region.top()))
    } else if region.left() - gap - size.x >= work.left() {
        Pos2::new(region.left() - gap - size.x, y_within(region.top()))
    } else if region.bottom() + gap + size.y <= work.bottom() {
        Pos2::new(centred_x, region.bottom() + gap)
    } else if region.top() - gap - size.y >= work.top() {
        Pos2::new(centred_x, region.top() - gap - size.y)
    } else {
        Pos2::new(
            x_within(region.right() - gap - size.x),
            y_within(region.top() + gap),
        )
    }
}

impl ScrollHud {
    pub fn show(&mut self, ctx: &egui::Context, request: ScrollRequest, status: Arc<ScrollStatus>) {
        let region = Rect::from_min_size(
            Pos2::new(request.region.x as f32, request.region.y as f32),
            Vec2::new(request.region.width as f32, request.region.height as f32),
        );
        let centre = POINT {
            x: region.center().x as i32,
            y: region.center().y as i32,
        };
        let (work, dpi) = window::work_area_at(centre).unwrap_or((region, 1.0));
        let scale = window::sanitize_scale(dpi * ctx.zoom_factor());
        let size = panel_size(region.height() / scale);
        let origin = place(region, work, size * scale, 12.0 * scale);
        log::info!("Scrolling capture panel goes to {origin:?} at scale {scale}");
        self.shown = Some(Shown {
            status,
            frame: RegionFrame::show(
                request.region,
                request.monitor,
                (3.0 * scale).round().max(1.0) as i32,
            ),
            preview: Arc::default(),
            origin,
            size,
            scale,
            clear_of_region: !Rect::from_min_size(origin, size * scale).intersects(region),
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
        shown.frame.set_paused(shown.status.progress().1);
        // Keeps the frame's color current while nothing else repaints the root window.
        ctx.request_repaint_after(Duration::from_millis(100));
        if !shown.revealed {
            if !shown.styled && window::apply_tool_window_dwm_styling(SCROLL_HUD_TITLE) {
                shown.styled = true;
                // Exact placement and DPI, above the dimming.
                let rect_phys = crate::capture::ScreenRect {
                    x: shown.origin.x.round() as i32,
                    y: shown.origin.y.round() as i32,
                    width: (shown.size.x * shown.scale).round().max(1.0) as i32,
                    height: (shown.size.y * shown.scale).round().max(1.0) as i32,
                };
                window::place_window_phys(SCROLL_HUD_TITLE, rect_phys, true);
            }
            shown.excluded =
                shown.excluded || window::exclude_window_from_capture(SCROLL_HUD_TITLE);
            let waited = shown.since.elapsed() >= EXCLUDE_TIMEOUT;
            if shown.styled && (shown.excluded || (waited && shown.clear_of_region)) {
                shown.revealed = true;
                log::info!(
                    "Scrolling capture panel shown (excluded: {})",
                    shown.excluded
                );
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
            .with_position(shown.origin / shown.scale)
            .with_inner_size(shown.size);
        let status = Arc::clone(&shown.status);
        let preview = Arc::clone(&shown.preview);

        ctx.show_viewport_deferred(viewport_id(), builder, move |ui, _| {
            panel(ui, &status, &preview);
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        });
    }
}

/// The newest preview as a texture.
fn texture(
    ctx: &egui::Context,
    status: &ScrollStatus,
    slot: &PreviewSlot,
) -> Option<TextureHandle> {
    let mut slot = slot.lock().unwrap_or_else(|err| err.into_inner());
    let seen = slot.as_ref().map_or(0, |&(version, _)| version);
    if let Some((version, frame)) = status.preview_after(seen) {
        let image =
            egui::ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.pixels);
        let handle = ctx.load_texture("scroll-preview", image, TextureOptions::LINEAR);
        *slot = Some((version, handle));
    }
    slot.as_ref().map(|(_, handle)| handle.clone())
}

/// Fits the width of `area`, and once the image outgrows it shows the newest rows at the bottom.
fn paint_preview(painter: &egui::Painter, area: Rect, texture: &TextureHandle) {
    let image = texture.size_vec2();
    let width = area.width().min(image.x);
    let height = image.y * width / image.x;
    let visible = height.min(area.height());
    let target = Rect::from_min_size(
        Pos2::new(area.center().x - width * 0.5, area.top()),
        Vec2::new(width, visible),
    );
    let newest = Rect::from_min_max(Pos2::new(0.0, 1.0 - visible / height), Pos2::new(1.0, 1.0));
    painter.image(texture.id(), target, newest, Color32::WHITE);
}

/// The panel itself. Returns the space its content needed and the space it had.
fn panel(ui: &mut egui::Ui, status: &ScrollStatus, preview: &PreviewSlot) -> (Rect, Rect) {
    let (rows, paused) = status.progress();
    egui::CentralPanel::default()
        .frame(hud_frame().inner_margin(6.0))
        .show(ui, |ui| {
            let available = ui.max_rect();
            ui.spacing_mut().item_spacing = Vec2::new(2.0, 4.0);

            let preview_height =
                (available.height() - HINT_HEIGHT - ROW_HEIGHT - 2.0 * 4.0).max(0.0);
            let (area, _) = ui
                .allocate_exact_size(Vec2::new(available.width(), preview_height), Sense::hover());
            ui.painter().rect_filled(area, theme::RADIUS_MD, PREVIEW_BG);
            if let Some(texture) = texture(ui.ctx(), status, preview) {
                paint_preview(ui.painter(), area, &texture);
            }

            let (hint, color) = match (paused, status.pointer_needed()) {
                (true, true) => ("Paused · keep the pointer in the frame", theme::WARN_TEXT),
                (true, false) => ("Paused while you move over the frame", theme::WARN_TEXT),
                (false, true) => ("Keep the pointer in the frame", theme::TEXT_MUTED),
                (false, false) => ("Your mouse is free · Esc stops", theme::TEXT_MUTED),
            };
            let (line, _) =
                ui.allocate_exact_size(Vec2::new(available.width(), HINT_HEIGHT), Sense::hover());
            let hint = ui.painter().text(
                line.center(),
                Align2::CENTER_CENTER,
                hint,
                FontId::proportional(11.5),
                color,
            );

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
                let dot = if paused {
                    theme::WARN_TEXT
                } else {
                    theme::ACCENT_PICK
                };
                paint_status_dot(ui, dot, 1.0);
                let font = FontId::proportional(13.0);
                let length = format!("{rows} px");
                hud_status_text(ui, &length, font, theme::TEXT_PRIMARY, 4.0, 4.0);
                hud_divider(ui);
                if hud_stop_btn(ui, "Stop and keep the capture (Esc)") {
                    status.finish();
                }
                if hud_text_btn(ui, "Cancel", false, "Discard the capture") {
                    status.cancel();
                }
            });
            (ui.min_rect().union(hint), available)
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::super::stitch::Frame;
    use super::*;

    #[test]
    fn the_panel_fits_its_window_in_every_state() {
        let ctx = egui::Context::default();
        theme::apply_theme(&ctx);
        let status = ScrollStatus::default();
        status.set_preview(Frame {
            width: 400,
            height: 900,
            pixels: vec![200; 400 * 900 * 4],
        });
        let preview = PreviewSlot::default();
        let longest = super::super::engine::MAX_ROWS;
        for (rows, paused, pointer_needed) in [
            (longest, false, false),
            (longest, false, true),
            (0, true, false),
            (0, true, true),
        ] {
            status.report(rows, paused);
            status.set_pointer_needed(pointer_needed);
            let size = panel_size(80.0);
            // Fonts load on the first frame, so measure the second.
            let mut fit = (Rect::NOTHING, Rect::NOTHING);
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| fit = panel(ui, &status, &preview));
                out.textures_delta.clear();
            }
            let (needed, available) = fit;
            assert!(needed.width() > 100.0, "{needed:?}");
            assert!(
                available.expand(0.5).contains_rect(needed),
                "paused={paused}: {needed:?} in {available:?}"
            );
        }
        assert!(preview.lock().unwrap().is_some(), "the preview was drawn");
    }

    #[test]
    fn the_panel_stays_off_the_selection_while_there_is_room() {
        let work = Rect::from_min_size(Pos2::ZERO, Vec2::new(2880.0, 1700.0));
        let size = Vec2::new(440.0, 720.0);
        let selection = |x, y, w, h| Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h));
        let covers = |region: Rect| {
            let origin = place(region, work, size, 20.0);
            let panel = Rect::from_min_size(origin, size);
            assert!(work.contains_rect(panel), "{panel:?} leaves the screen");
            (origin, panel.intersects(region))
        };

        // Right of it, else left of it.
        assert_eq!(covers(selection(600.0, 240.0, 1150.0, 470.0)).0.x, 1770.0);
        assert_eq!(covers(selection(1800.0, 240.0, 1000.0, 470.0)).0.x, 1340.0);
        // Too wide for either side: below, else above.
        assert_eq!(
            covers(selection(0.0, 0.0, 2880.0, 600.0)),
            (Pos2::new(1220.0, 620.0), false)
        );
        assert_eq!(
            covers(selection(0.0, 900.0, 2880.0, 800.0)),
            (Pos2::new(1220.0, 160.0), false)
        );
        // The whole screen leaves only the inside.
        assert!(covers(selection(0.0, 0.0, 2880.0, 1700.0)).1);
    }
}
