use super::SnipOverlaySession;
use crate::capture::ScreenRect;
use crate::snip::annotate::AnnotationTool;
use crate::snip::state::{CaptureShape, OverlayStage, SnipCommand};
use egui::{FocusDirection, InputState, Key, Modifiers};

impl SnipOverlaySession {
    pub(super) fn handle_keyboard(&mut self, ctx: &egui::Context) -> Option<SnipCommand> {
        if self.pending_text.is_some() {
            return None;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            return Some(SnipCommand::Cancel);
        }
        match self.stage {
            OverlayStage::Idle => self.handle_idle_keyboard(ctx),
            OverlayStage::Adjusting { rect, drag: None } if self.in_progress.is_none() => {
                ctx.input(|input| self.handle_adjusting_keyboard(input, rect))
            }
            _ => None,
        }
    }

    fn handle_idle_keyboard(&mut self, ctx: &egui::Context) -> Option<SnipCommand> {
        let (tab_next, tab_prev, a, w, f, enter) = ctx.input_mut(|i| {
            let plain = !i.modifiers.ctrl && !i.modifiers.alt && !i.modifiers.command;
            let tab_prev = plain && i.modifiers.shift && i.consume_key(Modifiers::SHIFT, Key::Tab);
            let tab_next = plain && !i.modifiers.shift && i.consume_key(Modifiers::NONE, Key::Tab);
            (
                tab_next,
                tab_prev,
                plain && i.key_pressed(Key::A),
                plain && i.key_pressed(Key::W),
                plain && i.key_pressed(Key::F),
                plain && i.consume_key(Modifiers::NONE, Key::Enter),
            )
        });
        let bounds = self.window.bounds;
        if tab_next || tab_prev {
            self.capture_shape = self.capture_shape.cycle(self.monitors.len() > 1, tab_prev);
            // egui Tab traversal would focus a mode button and intercept Enter.
            ctx.memory_mut(|m| {
                m.move_focus(FocusDirection::None);
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
            return None;
        } else if a {
            self.capture_shape = CaptureShape::Area;
        } else if w {
            self.capture_shape = CaptureShape::Window;
        } else if f {
            return self.activate_capture_shape(CaptureShape::FullScreen, bounds);
        } else if enter && let Some(target) = self.shape_click_target(self.last_cursor_phys, bounds)
        {
            return self.lock_selection(target, bounds);
        }
        None
    }

    fn handle_adjusting_keyboard(
        &mut self,
        input: &InputState,
        rect: ScreenRect,
    ) -> Option<SnipCommand> {
        let ctrl = input.modifiers.matches_logically(Modifiers::CTRL);
        let plain = !ctrl && !input.modifiers.alt;
        let pressed = |key| input.key_pressed(key);
        if ctrl && pressed(Key::Z) && !input.modifiers.shift {
            if self.doc.undo() {
                self.doc_revision = self.doc_revision.wrapping_add(1);
            }
        } else if ctrl && (pressed(Key::Y) || (pressed(Key::Z) && input.modifiers.shift)) {
            if self.doc.redo() {
                self.doc_revision = self.doc_revision.wrapping_add(1);
            }
        } else if plain && let Some(tool) = tool_shortcut(input) {
            self.toggle_tool(tool);
        } else if pressed(Key::Enter) || (ctrl && pressed(Key::C)) {
            return Some(SnipCommand::CopyImage);
        } else if ctrl && pressed(Key::S) {
            return Some(SnipCommand::SavePng);
        } else if plain && pressed(Key::P) {
            return Some(SnipCommand::PinToScreen);
        } else if plain && pressed(Key::O) {
            return Some(SnipCommand::OcrCopy);
        } else if plain && pressed(Key::T) {
            return Some(SnipCommand::Translate);
        } else if plain && pressed(Key::Q) {
            return Some(SnipCommand::QuickAsk);
        } else if plain && pressed(Key::E) {
            return Some(SnipCommand::ExplainCode);
        } else {
            self.nudge_selection(input, rect);
        }
        None
    }

    fn nudge_selection(&mut self, input: &InputState, mut rect: ScreenRect) {
        let step = if input.modifiers.shift { 10 } else { 1 };
        let delta = |positive, negative| {
            if input.key_pressed(positive) {
                step
            } else if input.key_pressed(negative) {
                -step
            } else {
                0
            }
        };
        let dx = delta(Key::ArrowRight, Key::ArrowLeft);
        let dy = delta(Key::ArrowDown, Key::ArrowUp);
        if dx == 0 && dy == 0 {
            return;
        }
        let bounds = self.capture.bounds();
        let max_x = (bounds.right() - rect.width).max(bounds.x);
        let max_y = (bounds.bottom() - rect.height).max(bounds.y);
        rect.x = (rect.x + dx).clamp(bounds.x, max_x);
        rect.y = (rect.y + dy).clamp(bounds.y, max_y);
        self.stage = OverlayStage::Adjusting { rect, drag: None };
    }
}

fn tool_shortcut(input: &InputState) -> Option<AnnotationTool> {
    [
        (Key::Num1, AnnotationTool::Rect),
        (Key::Num2, AnnotationTool::Arrow),
        (Key::Num3, AnnotationTool::Pen),
        (Key::Num4, AnnotationTool::Highlight),
        (Key::Num5, AnnotationTool::Mosaic),
        (Key::Num6, AnnotationTool::Text),
    ]
    .into_iter()
    .find_map(|(key, tool)| input.key_pressed(key).then_some(tool))
}
