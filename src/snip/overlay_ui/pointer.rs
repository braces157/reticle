use super::{HANDLE_HIT_RADIUS, SnipOverlaySession};
use crate::capture::ScreenRect;
use crate::snip::annotate::{AnnotationDoc, AnnotationTool, DraftAnnotation};
use crate::snip::state::{
    CaptureShape, DragMode, OverlayStage, ResizeHandle, ScreenPt, SnipCommand, apply_drag,
    hit_test_handle, logical_to_phys, phys_rect_to_logical,
};
use egui::{CursorIcon, Pos2, Rect};

impl SnipOverlaySession {
    pub(super) fn handle_pointer(
        &mut self,
        ctx: &egui::Context,
        response: &egui::Response,
        canvas: Rect,
        bounds: ScreenRect,
        hover_pos: Option<Pos2>,
    ) -> Option<SnipCommand> {
        ctx.set_cursor_icon(self.cursor_icon_for_stage(canvas, bounds, hover_pos));
        let (interact_pos, down, pressed, released, secondary) = ctx.input(|i| {
            let pointer = &i.pointer;
            (
                pointer.interact_pos().or(hover_pos),
                pointer.primary_down(),
                pointer.primary_pressed(),
                pointer.primary_released(),
                pointer.secondary_clicked(),
            )
        });
        if secondary {
            return self.handle_secondary_click();
        }
        let done = released || !down;
        let physical = |pos| logical_to_phys(pos, canvas, bounds);
        if let Some(draft) = self.in_progress.take() {
            self.update_draft(draft, interact_pos.map(physical), done);
            return None;
        }

        if let OverlayStage::Adjusting { rect, drag } = self.stage {
            let selection = phys_rect_to_logical(rect, canvas, bounds);
            if self.active_tool.is_none()
                && matches!(drag, None | Some(DragMode::Move { .. }))
                && response.double_clicked()
                && interact_pos.is_some_and(|pos| selection.contains(pos))
            {
                return Some(SnipCommand::CopyImage);
            }
            if let Some(drag) = drag {
                let rect = interact_pos.map_or(rect, |pos| apply_drag(drag, physical(pos), bounds));
                self.stage = OverlayStage::Adjusting {
                    rect,
                    drag: (!done).then_some(drag),
                };
                return None;
            }
            let pos = interact_pos?;
            if pressed {
                return self.begin_adjustment(rect, selection, pos, physical(pos), bounds);
            }
            return None;
        }

        self.handle_selection(ctx, canvas, bounds, interact_pos, down)
    }

    fn handle_selection(
        &mut self,
        ctx: &egui::Context,
        canvas: Rect,
        bounds: ScreenRect,
        interact_pos: Option<Pos2>,
        down: bool,
    ) -> Option<SnipCommand> {
        let physical = |pos| logical_to_phys(pos, canvas, bounds);
        let (press, release) = primary_events(ctx, self.stage == OverlayStage::Idle);
        if let Some(press) = press {
            let anchor = physical(press);
            if let Some(target) = self.shape_click_target(anchor, bounds) {
                return self.lock_selection(target, bounds);
            }
            self.stage = OverlayStage::Selecting {
                anchor,
                current: anchor,
            };
        }
        if let OverlayStage::Selecting { anchor, current } = self.stage {
            let current = release.or(interact_pos).map_or(current, physical);
            if release.is_some() || !down {
                let rect = ScreenRect::from_points(anchor.x, anchor.y, current.x, current.y)
                    .clamp_to(bounds);
                if rect.is_valid_snip() {
                    return self.finish_selection(rect);
                }
                self.stage = OverlayStage::Idle;
            } else {
                self.stage = OverlayStage::Selecting { anchor, current };
            }
        }
        None
    }

    fn begin_adjustment(
        &mut self,
        rect: ScreenRect,
        sel_log: Rect,
        pos: Pos2,
        pt: ScreenPt,
        bounds: ScreenRect,
    ) -> Option<SnipCommand> {
        self.color_popover_open = false;
        self.commit_pending_text();
        if let Some(handle) = hit_test_handle(pos, sel_log, HANDLE_HIT_RADIUS) {
            self.stage = OverlayStage::Adjusting {
                rect,
                drag: Some(DragMode::Resize {
                    handle,
                    original: rect,
                }),
            };
        } else if sel_log.contains(pos) {
            if let Some(tool) = self.active_tool {
                self.begin_tool_at(tool, pt);
            } else {
                self.stage = OverlayStage::Adjusting {
                    rect,
                    drag: Some(DragMode::Move {
                        grab_x: pt.x - rect.x,
                        grab_y: pt.y - rect.y,
                        original: rect,
                    }),
                };
            }
        } else if self.active_tool.is_none() {
            if let Some(target) = self.shape_click_target(pt, bounds) {
                return self.lock_selection(target, bounds);
            }
            let had_ops = !self.doc.is_empty();
            if had_ops || self.doc.can_redo() {
                self.doc = AnnotationDoc::default();
                if had_ops {
                    self.doc_revision = self.doc_revision.wrapping_add(1);
                }
            }
            self.stage = OverlayStage::Selecting {
                anchor: pt,
                current: pt,
            };
        }
        None
    }

    fn update_draft(&mut self, mut draft: DraftAnnotation, pt: Option<ScreenPt>, done: bool) {
        if let Some(pt) = pt {
            draft.update(pt);
        }
        if !done {
            self.in_progress = Some(draft);
        } else if draft.is_meaningful() {
            self.doc.push(draft.op);
            self.doc_revision = self.doc_revision.wrapping_add(1);
        }
    }

    pub(super) fn handle_secondary_click(&mut self) -> Option<SnipCommand> {
        if self.pending_text.take().is_some() {
            self.text_box_rect = None;
        } else if self.in_progress.is_some() {
            self.in_progress = None;
        } else if self.active_tool.is_some() {
            self.active_tool = None;
        } else if self.stage == OverlayStage::Idle {
            return Some(SnipCommand::Cancel);
        } else {
            let had_ops = !self.doc.is_empty();
            if had_ops || self.doc.can_redo() {
                self.doc = AnnotationDoc::default();
                if had_ops {
                    self.doc_revision = self.doc_revision.wrapping_add(1);
                }
            }
            self.stage = OverlayStage::Idle;
            if self.capture_shape == CaptureShape::FullScreen && self.monitors.len() <= 1 {
                self.capture_shape = CaptureShape::Area;
            }
        }
        None
    }

    fn cursor_icon_for_stage(
        &self,
        canvas: Rect,
        bounds: ScreenRect,
        hover: Option<Pos2>,
    ) -> CursorIcon {
        match self.stage {
            OverlayStage::Idle if self.capture_shape != CaptureShape::Area => {
                CursorIcon::PointingHand
            }
            OverlayStage::Adjusting { rect, drag } if self.in_progress.is_none() => match drag {
                Some(DragMode::Move { .. }) => CursorIcon::Grabbing,
                Some(DragMode::Resize { handle, .. }) => handle_cursor(handle),
                None => self.hover_cursor(hover, phys_rect_to_logical(rect, canvas, bounds)),
            },
            _ => CursorIcon::Crosshair,
        }
    }

    fn hover_cursor(&self, hover: Option<Pos2>, selection: Rect) -> CursorIcon {
        let Some(pos) = hover else {
            return CursorIcon::Crosshair;
        };
        if let Some(handle) = hit_test_handle(pos, selection, HANDLE_HIT_RADIUS) {
            return handle_cursor(handle);
        }
        if !selection.contains(pos) {
            return CursorIcon::Crosshair;
        }
        match self.active_tool {
            Some(AnnotationTool::Text) => CursorIcon::Text,
            Some(_) => CursorIcon::Crosshair,
            None => CursorIcon::Grab,
        }
    }
}

// A single egui frame may contain both endpoints followed by unrelated pointer motion.
fn primary_events(ctx: &egui::Context, idle: bool) -> (Option<Pos2>, Option<Pos2>) {
    ctx.input(|i| {
        let mut buttons = i.events.iter().filter_map(|event| match event {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                ..
            } => Some((*pressed, *pos)),
            _ => None,
        });
        let press = if idle {
            buttons.find_map(|(down, pos)| down.then_some(pos))
        } else {
            None
        };
        let release = buttons.find_map(|(down, pos)| (!down).then_some(pos));
        (press, release)
    })
}

fn handle_cursor(handle: ResizeHandle) -> CursorIcon {
    match handle {
        ResizeHandle::Nw | ResizeHandle::Se => CursorIcon::ResizeNwSe,
        ResizeHandle::Ne | ResizeHandle::Sw => CursorIcon::ResizeNeSw,
        ResizeHandle::N | ResizeHandle::S => CursorIcon::ResizeVertical,
        ResizeHandle::E | ResizeHandle::W => CursorIcon::ResizeHorizontal,
    }
}
