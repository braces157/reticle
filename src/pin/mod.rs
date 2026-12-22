mod win32;

use crate::capture::CroppedImage;
use crate::snip::SnipCommand;
use crate::ui::theme;
use egui::{
    Color32, ColorImage, CornerRadius, CursorIcon, FontId, Frame, Key, Modifiers, Pos2, Rect,
    Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, ViewportBuilder,
    ViewportCommand, ViewportId,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 4.0;
const MIN_OPACITY: f32 = 0.2;
const MAX_OPACITY: f32 = 1.0;
const HUD_DURATION: Duration = Duration::from_millis(1100);

pub struct PinCommandEvent {
    pub pin_id: u64,
    pub cropped: Arc<CroppedImage>,
    pub command: SnipCommand,
}

struct PinRuntimeState {
    title: String,
    cropped: Arc<CroppedImage>,
    texture: TextureHandle,
    base_size: Vec2,
    zoom: f32,
    opacity: f32,
    applied_opacity: f32,
    dwm_styled: bool,
    hud_notice: Option<(String, Instant)>,
    close_requested: bool,
    close_all_requested: bool,
}

struct PinnedSnip {
    id: u64,
    viewport_id: ViewportId,
    builder: ViewportBuilder,
    state: Arc<Mutex<PinRuntimeState>>,
}

impl PinRuntimeState {
    fn current_size(&self) -> Vec2 {
        Vec2::new(
            (self.base_size.x * self.zoom).max(40.0),
            (self.base_size.y * self.zoom).max(40.0),
        )
    }

    fn apply_scroll(&mut self, ctx: &egui::Context, scroll_y: f32, shift: bool) {
        let steps = if scroll_y > 0.0 { 1.0 } else { -1.0 };
        if shift {
            self.opacity = clamp_opacity(self.opacity + steps * 0.1);
            let pct = (self.opacity * 100.0).round() as u32;
            self.hud_notice = Some((format!("Opacity {pct}%"), Instant::now() + HUD_DURATION));
        } else {
            self.zoom = clamp_zoom(self.zoom * if steps > 0.0 { 1.1 } else { 1.0 / 1.1 });
            let size = self.current_size();
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            let pct = (self.zoom * 100.0).round() as u32;
            self.hud_notice = Some((format!("{pct}%"), Instant::now() + HUD_DURATION));
        }
        ctx.request_repaint();
    }

    fn reset_view(&mut self, ctx: &egui::Context) {
        self.zoom = 1.0;
        self.opacity = 1.0;
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(self.current_size()));
        self.hud_notice = Some(("100%".to_string(), Instant::now() + HUD_DURATION));
        ctx.request_repaint();
    }

    fn request_close(&mut self, ctx: &egui::Context) {
        self.close_requested = true;
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    fn render(
        &mut self,
        ui: &mut egui::Ui,
        total_pins: usize,
        push_event: impl Fn(&Arc<CroppedImage>, SnipCommand),
    ) {
        self.sync_win32_style();
        let ctx = ui.ctx();
        if ctx.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape)) {
            self.request_close(ctx);
            return;
        }
        self.handle_shortcuts(ctx, &push_event);

        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ui, |ui| {
                let rect = ui.max_rect();
                let response = ui.allocate_rect(rect, Sense::click_and_drag());
                let painter = ui.painter_at(rect);

                painter.image(
                    self.texture.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );

                self.paint_overlay_controls(&painter, rect, &response);
                self.paint_hud_notice(&painter, rect);
                response.context_menu(|ui| self.render_context_menu(ui, total_pins, &push_event));
            });
    }

    fn handle_shortcuts(
        &mut self,
        ctx: &egui::Context,
        push_event: impl FnOnce(&Arc<CroppedImage>, SnipCommand),
    ) {
        let (command, reset, scroll_y, shift) = ctx.input(|i| {
            let ctrl = i.modifiers.matches_logically(Modifiers::CTRL);
            let plain = !ctrl && !i.modifiers.alt;
            let command = if ctrl && i.key_pressed(Key::C) {
                Some(SnipCommand::CopyImage)
            } else if ctrl && i.key_pressed(Key::S) {
                Some(SnipCommand::SavePng)
            } else if plain && i.key_pressed(Key::O) {
                Some(SnipCommand::OcrCopy)
            } else if plain && i.key_pressed(Key::T) {
                Some(SnipCommand::Translate)
            } else {
                None
            };
            (
                command,
                i.key_pressed(Key::Num0),
                i.smooth_scroll_delta.y,
                i.modifiers.shift,
            )
        });
        if let Some(command) = command {
            push_event(&self.cropped, command);
        } else if reset {
            self.reset_view(ctx);
        }
        if scroll_y.abs() > 0.1 {
            self.apply_scroll(ctx, scroll_y, shift);
        }
    }

    fn paint_overlay_controls(
        &mut self,
        painter: &egui::Painter,
        rect: Rect,
        response: &egui::Response,
    ) {
        let ctx = painter.ctx();
        let hovered = ctx.input(|i| i.pointer.has_pointer());
        let border_col = if hovered {
            theme::ACCENT_PICK
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 42)
        };
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(if hovered { 1.5 } else { 1.0 }, border_col),
            StrokeKind::Inside,
        );

        let close_btn_rect = Rect::from_min_size(
            Pos2::new(rect.right() - 26.0, rect.top() + 6.0),
            Vec2::splat(20.0),
        );
        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        let over_close = hovered && pointer_pos.is_some_and(|p| close_btn_rect.contains(p));

        if hovered && rect.width() >= 56.0 && rect.height() >= 36.0 {
            paint_close_button(painter, close_btn_rect.center(), over_close);
        }

        if over_close {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
            if ctx.input(|i| i.pointer.primary_clicked()) {
                self.request_close(ctx);
            }
        } else {
            if response.hovered() {
                ctx.set_cursor_icon(CursorIcon::Grab);
            }
            if response.double_clicked() {
                self.request_close(ctx);
            } else if response.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
        }
    }

    fn paint_hud_notice(&mut self, painter: &egui::Painter, rect: Rect) {
        let Some((ref label, expires)) = self.hud_notice else {
            return;
        };
        if Instant::now() >= expires {
            self.hud_notice = None;
            return;
        }
        let font = FontId::monospace(11.5);
        let galley = painter.layout_no_wrap(label.clone(), font, theme::TEXT_PRIMARY);
        let pad = Vec2::new(7.0, 3.0);
        let pill = Rect::from_min_size(
            Pos2::new(rect.left() + 6.0, rect.top() + 6.0),
            galley.size() + pad * 2.0,
        );
        painter.rect_filled(
            pill,
            CornerRadius::same(10),
            Color32::from_rgba_unmultiplied(15, 15, 15, 236),
        );
        painter.rect_stroke(
            pill,
            CornerRadius::same(10),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 30)),
            StrokeKind::Inside,
        );
        painter.galley(pill.min + pad, galley, theme::TEXT_PRIMARY);
        painter
            .ctx()
            .request_repaint_after(Duration::from_millis(80));
    }

    fn render_context_menu(
        &mut self,
        ui: &mut egui::Ui,
        total_pins: usize,
        push_event: impl Fn(&Arc<CroppedImage>, SnipCommand),
    ) {
        let action = |ui: &mut egui::Ui, label: &str, command| {
            if ui.button(label).clicked() {
                push_event(&self.cropped, command);
                ui.close();
            }
        };
        action(ui, "Copy Image  (Ctrl+C)", SnipCommand::CopyImage);
        action(ui, "Save PNG  (Ctrl+S)", SnipCommand::SavePng);
        ui.separator();
        action(ui, "OCR Copy Text  (O)", SnipCommand::OcrCopy);
        action(ui, "Translate  (T)", SnipCommand::Translate);
        action(ui, "Explain Code", SnipCommand::ExplainCode);
        ui.separator();
        if ui.button("Reset Zoom & Opacity  (0)").clicked() {
            self.reset_view(ui.ctx());
            ui.close();
        }
        if ui.button("Close Pin  (Esc)").clicked() {
            self.request_close(ui.ctx());
            ui.close();
        }
        if total_pins > 1 && ui.button("Close All Pins").clicked() {
            self.close_all_requested = true;
            ui.ctx().request_repaint_of(ViewportId::ROOT);
            ui.close();
        }
    }
}

fn paint_close_button(painter: &egui::Painter, c: Pos2, over_close: bool) {
    let bg = if over_close {
        theme::CLOSE_HOVER_BG
    } else {
        Color32::from_rgba_unmultiplied(15, 15, 15, 224)
    };
    painter.circle_filled(c, 10.0, bg);
    if !over_close {
        painter.circle_stroke(
            c,
            10.0,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 36)),
        );
    }
    let r = 3.2;
    let s = Stroke::new(1.35, theme::TEXT_PRIMARY);
    painter.line_segment(
        [Pos2::new(c.x - r, c.y - r), Pos2::new(c.x + r, c.y + r)],
        s,
    );
    painter.line_segment(
        [Pos2::new(c.x + r, c.y - r), Pos2::new(c.x - r, c.y + r)],
        s,
    );
}

impl PinnedSnip {
    fn new(id: u64, ctx: &egui::Context, cropped: Arc<CroppedImage>) -> Self {
        let ppp = ctx.pixels_per_point().max(1.0);
        let color_image = ColorImage::from_rgba_unmultiplied(
            [cropped.width as usize, cropped.height as usize],
            &cropped.rgba,
        );
        let texture = ctx.load_texture(
            format!("snip-pin-tex-{id}"),
            color_image,
            TextureOptions::LINEAR,
        );
        let initial_pos = Pos2::new(
            cropped.screen_rect.x as f32 / ppp,
            cropped.screen_rect.y as f32 / ppp,
        );
        let base_size = Vec2::new(
            (cropped.width as f32 / ppp).max(32.0),
            (cropped.height as f32 / ppp).max(32.0),
        );
        let title = format!("SnipPinViewport_{id}");
        let builder = ViewportBuilder::default()
            .with_title(&title)
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false)
            .with_has_shadow(true)
            .with_active(true)
            .with_visible(true)
            .with_position(initial_pos)
            .with_inner_size(Vec2::new(base_size.x.max(40.0), base_size.y.max(40.0)));

        let state = PinRuntimeState {
            title,
            cropped,
            texture,
            base_size,
            zoom: 1.0,
            opacity: 1.0,
            applied_opacity: 1.0,
            dwm_styled: false,
            hud_notice: None,
            close_requested: false,
            close_all_requested: false,
        };

        Self {
            id,
            viewport_id: ViewportId::from_hash_of(("snip-pin-viewport", id)),
            builder,
            state: Arc::new(Mutex::new(state)),
        }
    }
}

#[derive(Default)]
pub struct PinManager {
    pins: Vec<PinnedSnip>,
    next_id: u64,
    pending_events: Arc<Mutex<Vec<PinCommandEvent>>>,
}

impl PinManager {
    pub fn add_pin(&mut self, ctx: &egui::Context, cropped: Arc<CroppedImage>) {
        self.next_id = self.next_id.wrapping_add(1);
        let w = cropped.width;
        let h = cropped.height;
        let pin = PinnedSnip::new(self.next_id, ctx, cropped);
        log::info!("Created pinned screenshot #{} ({}x{})", pin.id, w, h);
        self.pins.push(pin);
        ctx.request_repaint();
    }

    pub fn close_all(&mut self, ctx: &egui::Context) {
        if !self.pins.is_empty() {
            for pin in &self.pins {
                ctx.send_viewport_cmd_to(pin.viewport_id, ViewportCommand::Close);
            }
            self.pins.clear();
            ctx.request_repaint();
        }
    }

    pub fn drain_pending_events(&mut self, ctx: &egui::Context) -> Vec<PinCommandEvent> {
        let mut close_all_requested = false;
        let mut close_ids = Vec::new();
        for pin in &self.pins {
            let st = pin.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.close_all_requested {
                close_all_requested = true;
            }
            if st.close_requested {
                close_ids.push((pin.id, pin.viewport_id));
            }
        }

        if close_all_requested {
            self.close_all(ctx);
        } else if !close_ids.is_empty() {
            for &(_, vp_id) in &close_ids {
                ctx.send_viewport_cmd_to(vp_id, ViewportCommand::Close);
            }
            self.pins
                .retain(|p| !close_ids.iter().any(|(id, _)| *id == p.id));
            ctx.request_repaint();
        }

        let mut queued = self
            .pending_events
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *queued)
    }

    // Immediate viewports panic in eframe 0.37 while the root window is hidden.
    pub fn render_all(&mut self, ctx: &egui::Context) -> Vec<PinCommandEvent> {
        let events = self.drain_pending_events(ctx);
        let total_pins = self.pins.len();

        for pin in &self.pins {
            let pin_id = pin.id;
            let vp_id = pin.viewport_id;
            let builder = pin.builder.clone();
            let state = Arc::clone(&pin.state);
            let pending_events = Arc::clone(&self.pending_events);

            ctx.show_viewport_deferred(vp_id, builder, move |ui, _| {
                let mut pin = state.lock().unwrap_or_else(|e| e.into_inner());
                let vp_ctx = ui.ctx().clone();

                pin.render(ui, total_pins, |cropped, command| {
                    pending_events
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(PinCommandEvent {
                            pin_id,
                            cropped: Arc::clone(cropped),
                            command,
                        });
                    vp_ctx.request_repaint_of(ViewportId::ROOT);
                });
            });
        }

        events
    }
}

pub fn clamp_zoom(z: f32) -> f32 {
    z.clamp(MIN_ZOOM, MAX_ZOOM)
}

pub fn clamp_opacity(o: f32) -> f32 {
    o.clamp(MIN_OPACITY, MAX_OPACITY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_shortcuts_dispatch_the_original_crop_and_reset_the_view() {
        let ctx = egui::Context::default();
        let crop = CroppedImage {
            width: 1,
            height: 1,
            rgba: vec![17, 83, 21, 255],
            screen_rect: crate::capture::ScreenRect {
                x: -100,
                y: 0,
                width: 1,
                height: 1,
            },
        };
        let pin = PinnedSnip::new(1, &ctx, Arc::new(crop));
        let mut state = pin.state.lock().unwrap();
        state.apply_scroll(&ctx, 1.0, false);
        state.apply_scroll(&ctx, -1.0, true);
        for (key, modifiers, expected) in [
            (Key::C, Modifiers::CTRL, Some(SnipCommand::CopyImage)),
            (Key::S, Modifiers::CTRL, Some(SnipCommand::SavePng)),
            (Key::O, Modifiers::NONE, Some(SnipCommand::OcrCopy)),
            (Key::T, Modifiers::NONE, Some(SnipCommand::Translate)),
            (Key::T, Modifiers::ALT, None),
            (Key::Num0, Modifiers::NONE, None),
        ] {
            let raw = egui::RawInput {
                events: vec![
                    egui::Event::ModifiersChanged(modifiers),
                    egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    },
                ],
                ..Default::default()
            };
            let mut command = None;
            let mut out = ctx.run_ui(raw, |ui| {
                state.handle_shortcuts(ui.ctx(), |crop, action| {
                    assert_eq!(crop.rgba, [17, 83, 21, 255]);
                    command = Some(action);
                });
            });
            out.textures_delta.clear();
            assert_eq!(command, expected);
            let view = if key == Key::Num0 {
                (1.0, 1.0)
            } else {
                (1.1, 0.9)
            };
            assert_eq!((state.zoom, state.opacity), view);
        }
    }

    #[test]
    fn clamps_zoom_and_opacity_to_safe_bounds() {
        assert_eq!(clamp_zoom(0.05), MIN_ZOOM);
        assert_eq!(clamp_zoom(10.0), MAX_ZOOM);
        assert_eq!(clamp_zoom(1.5), 1.5);

        assert_eq!(clamp_opacity(0.0), MIN_OPACITY);
        assert_eq!(clamp_opacity(2.0), MAX_OPACITY);
        assert_eq!(clamp_opacity(0.7), 0.7);
    }
}
