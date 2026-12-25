use super::{KeyOutcome, SnipOverlaySession};
use crate::capture::ScreenRect;
use crate::snip::annotate::AnnotationTool;
use crate::snip::state::{
    CaptureShape, OverlayIntent, OverlayStage, SnipCommand, active_monitor_for,
};
use egui::{FocusDirection, InputState, Key, Modifiers};

impl SnipOverlaySession {
    pub(super) fn handle_keyboard(&mut self, ctx: &egui::Context) -> Option<KeyOutcome> {
        if self.pending_text.is_some() {
            return None;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            return Some(KeyOutcome::Command(SnipCommand::Cancel));
        }
        match self.stage {
            OverlayStage::Idle => self.handle_idle_keyboard(ctx),
            OverlayStage::Adjusting { rect, drag: None } if self.in_progress.is_none() => {
                ctx.input(|input| self.handle_adjusting_keyboard(input, rect))
            }
            _ => None,
        }
    }

    fn handle_idle_keyboard(&mut self, ctx: &egui::Context) -> Option<KeyOutcome> {
        let (tab_next, tab_prev, a, w, f, r, enter) = ctx.input_mut(|i| {
            let plain = !i.modifiers.ctrl && !i.modifiers.alt && !i.modifiers.command;
            let tab_prev = plain && i.modifiers.shift && i.consume_key(Modifiers::SHIFT, Key::Tab);
            let tab_next = plain && !i.modifiers.shift && i.consume_key(Modifiers::NONE, Key::Tab);
            (
                tab_next,
                tab_prev,
                plain && i.key_pressed(Key::A),
                plain && i.key_pressed(Key::W),
                plain && i.key_pressed(Key::F),
                plain && i.key_pressed(Key::R),
                plain && i.consume_key(Modifiers::NONE, Key::Enter),
            )
        });
        let bounds = self.window.bounds;
        if tab_next || tab_prev {
            self.capture_shape =
                self.capture_shape
                    .cycle_for_intent(self.intent, self.monitors.len() > 1, tab_prev);
            self.record_hint = None;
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
            self.record_hint = None;
        } else if w {
            self.capture_shape = CaptureShape::Window;
            self.record_hint = None;
        } else if f {
            self.record_hint = None;
            return self
                .activate_capture_shape(CaptureShape::FullScreen, bounds)
                .map(KeyOutcome::Command);
        } else if r && self.intent == OverlayIntent::Still {
            self.set_intent(OverlayIntent::Record, bounds);
        } else if enter {
            return self
                .try_click_shape_target(self.last_cursor_phys, bounds)
                .map(KeyOutcome::Command);
        }
        None
    }

    fn handle_adjusting_keyboard(
        &mut self,
        input: &InputState,
        rect: ScreenRect,
    ) -> Option<KeyOutcome> {
        let ctrl = input.modifiers.matches_logically(Modifiers::CTRL);
        let plain = !ctrl && !input.modifiers.alt;
        let pressed = |key| input.key_pressed(key);

        if self.intent == OverlayIntent::Record {
            let bounds = self.window.bounds;
            if pressed(Key::Enter) || (plain && pressed(Key::R)) {
                return self.build_record_request(bounds).map(KeyOutcome::Record);
            }
            let mon = active_monitor_for(rect, &self.monitors, bounds);
            if self.nudge_selection_within(input, rect, mon) {
                self.locked_window = None;
                self.locked_monitor = None;
                self.record_hint = None;
            }
            return None;
        }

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
        } else if plain && pressed(Key::R) {
            self.set_intent(OverlayIntent::Record, self.window.bounds);
        } else if pressed(Key::Enter) || (ctrl && pressed(Key::C)) {
            return Some(KeyOutcome::Command(SnipCommand::CopyImage));
        } else if ctrl && pressed(Key::S) {
            return Some(KeyOutcome::Command(SnipCommand::SavePng));
        } else if plain && pressed(Key::S) && self.scroll_blocker().is_none() {
            return Some(KeyOutcome::Command(SnipCommand::ScrollCapture));
        } else if plain && pressed(Key::P) {
            return Some(KeyOutcome::Command(SnipCommand::PinToScreen));
        } else if plain && pressed(Key::O) {
            return Some(KeyOutcome::Command(SnipCommand::OcrCopy));
        } else if plain && pressed(Key::T) {
            return Some(KeyOutcome::Command(SnipCommand::Translate));
        } else if plain && pressed(Key::Q) {
            return Some(KeyOutcome::Command(SnipCommand::QuickAsk));
        } else if plain && pressed(Key::E) {
            return Some(KeyOutcome::Command(SnipCommand::ExplainCode));
        } else {
            let bounds = self.capture.bounds();
            self.nudge_selection_within(input, rect, bounds);
        }
        None
    }

    fn nudge_selection_within(
        &mut self,
        input: &InputState,
        mut rect: ScreenRect,
        bounds: ScreenRect,
    ) -> bool {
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
            return false;
        }
        let max_x = (bounds.right() - rect.width).max(bounds.x);
        let max_y = (bounds.bottom() - rect.height).max(bounds.y);
        let next_x = (rect.x + dx).clamp(bounds.x, max_x);
        let next_y = (rect.y + dy).clamp(bounds.y, max_y);
        if next_x == rect.x && next_y == rect.y {
            return false;
        }
        rect.x = next_x;
        rect.y = next_y;
        self.stage = OverlayStage::Adjusting { rect, drag: None };
        true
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
