mod win32;

use crate::capture::{CroppedImage, ScreenRect};
use crate::snip::SnipCommand;
use crate::ui::{theme, window};
use egui::{
    Color32, ColorImage, CornerRadius, CursorIcon, FontId, Frame, Key, Margin, Modifiers, Popup,
    Pos2, Rect, Sense, Shadow, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
    ViewportBuilder, ViewportCommand, ViewportId,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 4.0;
const MIN_OPACITY: f32 = 0.2;
const MAX_OPACITY: f32 = 1.0;
const HUD_DURATION: Duration = Duration::from_millis(1100);

const SURFACE_BG: Color32 = theme::BG_WINDOW;
const SURFACE_BORDER: Color32 = theme::BORDER_SUBTLE;
const PIN_INNER_RIM: Color32 = Color32::from_rgba_premultiplied(46, 46, 46, 46); // rgba(255,255,255,.18)
const PIN_CLOSE_SIZE: f32 = 28.0; // .ib.hb
const PIN_CLOSE_RADIUS: u8 = 7;
const PIN_CLOSE_HOVER_BG: Color32 = Color32::from_rgb(44, 44, 48); // #1a1a1d + rgba(255,255,255,.07)
const PIN_CLOSE_BORDER: Color32 = Color32::from_rgba_premultiplied(28, 28, 28, 28);
const MENU_WIDTH: f32 = 210.0; // .menu.beside
const MENU_ROW_HEIGHT: f32 = 28.0; // .menurow
const MENU_ROW_HOVER_BG: Color32 = theme::BORDER_SUBTLE;
const MENU_LABEL_FG: Color32 = Color32::from_rgb(236, 236, 239); // #ececef
const MENU_HINT_FG: Color32 = Color32::from_rgb(133, 133, 142); // #85858e
const MENU_SEP_COLOR: Color32 = theme::BG_OVERLAY_BTN_HOVER;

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
    initial_phys: ScreenRect,
    placed: bool,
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
        let menu_id = egui::Id::unique(("reticle-pin-context-menu", self.title.as_str()));
        let menu_open = Popup::is_id_open(ctx, menu_id);

        if ctx.input(|i| i.viewport().close_requested()) {
            self.request_close(ctx);
            return;
        }
        if !menu_open && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.request_close(ctx);
            return;
        }
        if !menu_open {
            self.handle_shortcuts(ctx, &push_event);
        }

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

                self.paint_overlay_controls(&painter, rect, &response, menu_open);
                self.paint_hud_notice(&painter, rect);
                Popup::context_menu(&response)
                    .id(menu_id)
                    .frame(pin_menu_frame())
                    .show(|ui| {
                        let available = (rect.size() - Vec2::splat(12.)).max(Vec2::splat(28.));
                        egui::ScrollArea::both()
                            .min_scrolled_width(28.)
                            .min_scrolled_height(28.)
                            .max_width(available.x.min(MENU_WIDTH - 12.))
                            .max_height(available.y)
                            .show(ui, |ui| {
                                self.render_context_menu(ui, total_pins, &push_event)
                            });
                    });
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
        menu_open: bool,
    ) {
        let ctx = painter.ctx();
        let hovered = ctx.input(|i| i.pointer.has_pointer());
        painter.rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS_MD),
            Stroke::new(1.0, PIN_INNER_RIM),
            StrokeKind::Inside,
        );

        let close_btn_rect = pin_close_btn_rect(rect);
        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        let show_close = hovered && rect.width() >= 56.0 && rect.height() >= 44.0;
        let over_close =
            !menu_open && show_close && pointer_pos.is_some_and(|p| close_btn_rect.contains(p));

        if show_close {
            paint_close_button(painter, close_btn_rect, over_close);
        }

        if menu_open {
            return;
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
        let font = FontId::monospace(11.0);
        let galley = painter.layout_no_wrap(label.clone(), font, theme::TEXT_SECONDARY);
        let pad = Vec2::new(7.0, 4.0);
        let pill = Rect::from_min_size(
            Pos2::new(rect.left() + 6.0, rect.top() + 6.0),
            galley.size() + pad * 2.0,
        );
        painter.rect_filled(
            pill,
            CornerRadius::same(theme::RADIUS_SM),
            Color32::from_rgba_unmultiplied(SURFACE_BG.r(), SURFACE_BG.g(), SURFACE_BG.b(), 242),
        );
        painter.rect_stroke(
            pill,
            CornerRadius::same(theme::RADIUS_SM),
            Stroke::new(1.0, SURFACE_BORDER),
            StrokeKind::Inside,
        );
        painter.galley(pill.min + pad, galley, theme::TEXT_SECONDARY);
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
        ui.set_min_width(MENU_WIDTH - 12.0);
        ui.set_max_width(MENU_WIDTH - 12.0);
        ui.spacing_mut().item_spacing = Vec2::ZERO;

        let action = |ui: &mut egui::Ui, label: &str, hint: &str, command| {
            if menu_row(ui, label, hint) {
                push_event(&self.cropped, command);
                ui.close();
            }
        };
        action(ui, "Copy image", "Ctrl+C", SnipCommand::CopyImage);
        action(ui, "Save PNG", "Ctrl+S", SnipCommand::SavePng);
        menu_divider(ui);
        action(ui, "Extract text", "O", SnipCommand::OcrCopy);
        action(ui, "Translate", "T", SnipCommand::Translate);
        action(ui, "Explain code", "", SnipCommand::ExplainCode);
        menu_divider(ui);
        if menu_row(ui, "Reset view", "0") {
            self.reset_view(ui.ctx());
            ui.close();
        }
        if menu_row(ui, "Close pin", "Esc") {
            self.request_close(ui.ctx());
            ui.close();
        }
        if total_pins > 1 && menu_row(ui, "Close all pins", "") {
            self.close_all_requested = true;
            ui.ctx().request_repaint_of(ViewportId::ROOT);
            ui.close();
        }
    }
}

fn pin_menu_frame() -> Frame {
    Frame::new()
        .fill(SURFACE_BG)
        .stroke(Stroke::new(1.0, SURFACE_BORDER))
        .corner_radius(CornerRadius::same(theme::RADIUS_LG))
        .inner_margin(Margin::same(5))
        .shadow(Shadow {
            offset: [0, 10],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(110),
        })
}

fn menu_row(ui: &mut egui::Ui, label: &str, hint: &str) -> bool {
    let width = ui.available_width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, MENU_ROW_HEIGHT), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();

    if hovered {
        p.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_SM),
            MENU_ROW_HOVER_BG,
        );
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let label_galley =
        p.layout_no_wrap(label.to_string(), FontId::proportional(13.0), MENU_LABEL_FG);
    p.galley(
        Pos2::new(
            rect.left() + 10.0,
            rect.center().y - label_galley.size().y * 0.5,
        ),
        label_galley,
        MENU_LABEL_FG,
    );

    if !hint.is_empty() {
        let hint_galley =
            p.layout_no_wrap(hint.to_string(), FontId::proportional(12.0), MENU_HINT_FG);
        p.galley(
            Pos2::new(
                rect.right() - 10.0 - hint_galley.size().x,
                rect.center().y - hint_galley.size().y * 0.5,
            ),
            hint_galley,
            MENU_HINT_FG,
        );
    }

    resp.clicked()
}

fn menu_divider(ui: &mut egui::Ui) {
    let width = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 13.0), Sense::hover());
    let y = rect.center().y;
    ui.painter().line_segment(
        [
            Pos2::new(rect.left() + 10.0, y),
            Pos2::new(rect.right() - 10.0, y),
        ],
        Stroke::new(1.0, MENU_SEP_COLOR),
    );
}

fn pin_close_btn_rect(rect: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(rect.right() - 6.0 - PIN_CLOSE_SIZE, rect.top() + 6.0),
        Vec2::splat(PIN_CLOSE_SIZE),
    )
}

fn paint_close_button(painter: &egui::Painter, rect: Rect, over_close: bool) {
    let bg = if over_close {
        PIN_CLOSE_HOVER_BG
    } else {
        SURFACE_BG
    };
    let radius = CornerRadius::same(PIN_CLOSE_RADIUS);
    painter.rect_filled(rect, radius, bg);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, PIN_CLOSE_BORDER),
        StrokeKind::Inside,
    );
    let c = rect.center();
    let r = 4.2;
    let s = Stroke::new(1.5, Color32::WHITE);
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
        let target_scale = window::sanitize_scale(
            window::dpi_scale_at_rect(cropped.screen_rect) * ctx.zoom_factor(),
        );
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
            cropped.screen_rect.x as f32 / target_scale,
            cropped.screen_rect.y as f32 / target_scale,
        );
        let base_size = Vec2::new(
            (cropped.width as f32 / target_scale).max(32.0),
            (cropped.height as f32 / target_scale).max(32.0),
        );
        let initial_size = Vec2::new(base_size.x.max(40.0), base_size.y.max(40.0));
        let initial_phys = ScreenRect {
            x: cropped.screen_rect.x,
            y: cropped.screen_rect.y,
            width: (initial_size.x * target_scale).round().max(1.0) as i32,
            height: (initial_size.y * target_scale).round().max(1.0) as i32,
        };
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
            .with_inner_size(initial_size);

        let state = PinRuntimeState {
            title,
            cropped,
            texture,
            base_size,
            initial_phys,
            placed: false,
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

    #[test]
    fn pin_close_button_rect_matches_top_right_inset() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(450.0, 270.0));
        let close = pin_close_btn_rect(rect);
        assert_eq!(close.size(), Vec2::splat(28.0));
        assert_eq!(close.right(), 444.0);
        assert_eq!(close.top(), 6.0);
    }

    #[test]
    fn pin_close_click_and_escape_respect_open_context_menu() {
        let ctx = egui::Context::default();
        let crop = CroppedImage {
            width: 200,
            height: 150,
            rgba: vec![20; 200 * 150 * 4],
            screen_rect: crate::capture::ScreenRect {
                x: 100,
                y: 100,
                width: 200,
                height: 150,
            },
        };
        let pin = PinnedSnip::new(7, &ctx, Arc::new(crop));
        let mut state = pin.state.lock().unwrap();
        let menu_id = egui::Id::unique(("reticle-pin-context-menu", state.title.as_str()));
        let close_center =
            pin_close_btn_rect(Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 150.0))).center();

        // Simulate open context menu + pointer click over the close button rect.
        Popup::open_id(&ctx, menu_id);
        let click_events = vec![
            egui::Event::PointerMoved(close_center),
            egui::Event::PointerButton {
                pos: close_center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: close_center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ];
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 150.0))),
                events: click_events.clone(),
                ..Default::default()
            },
            |ui| {
                state.render(ui, 1, |_, _| {});
            },
        );
        out.textures_delta.clear();
        assert!(
            !state.close_requested,
            "menu open must block close-button click"
        );

        // Escape while menu is open must not close the pin itself.
        Popup::open_id(&ctx, menu_id);
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 150.0))),
                events: vec![egui::Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                state.render(ui, 1, |_, _| {});
            },
        );
        out.textures_delta.clear();
        assert!(
            !state.close_requested,
            "Escape while menu is open must not close pin"
        );

        // Once menu is closed, clicking the close button closes the pin.
        Popup::close_id(&ctx, menu_id);
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 150.0))),
                events: click_events,
                ..Default::default()
            },
            |ui| {
                state.render(ui, 1, |_, _| {});
            },
        );
        out.textures_delta.clear();
        assert!(
            state.close_requested,
            "clicking close button when menu closed must close pin"
        );
    }
}
