use super::paint::clamped_handle_center;
use super::*;
use crate::snip::state::{DragMode, ResizeHandle};
use crate::snip::toolbar::render_capture_mode_bar;
use crate::snip::win32::{compute_overlay_window_styles, is_gl_canvas_synced};
use egui::{Modifiers, ViewportCommand};
use windows::Win32::UI::WindowsAndMessaging::{
    WS_CAPTION, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
    WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

#[test]
fn adjustment_shortcuts_dispatch_commands_and_toggle_each_tool() {
    let ctx = egui::Context::default();
    let mut session = make_test_session(&ctx, vec![], vec![], SnipMode::Interactive);
    session.finish_selection(session.capture.bounds());
    for (key, modifiers, command) in [
        (Key::Enter, Modifiers::NONE, SnipCommand::CopyImage),
        (Key::C, Modifiers::CTRL, SnipCommand::CopyImage),
        (Key::S, Modifiers::CTRL, SnipCommand::SavePng),
        (Key::S, Modifiers::NONE, SnipCommand::ScrollCapture),
        (Key::P, Modifiers::NONE, SnipCommand::PinToScreen),
        (Key::O, Modifiers::NONE, SnipCommand::OcrCopy),
        (Key::T, Modifiers::NONE, SnipCommand::Translate),
        (Key::Q, Modifiers::NONE, SnipCommand::QuickAsk),
        (Key::E, Modifiers::NONE, SnipCommand::ExplainCode),
        (Key::Escape, Modifiers::NONE, SnipCommand::Cancel),
    ] {
        assert_eq!(press_key(&ctx, &mut session, key, modifiers), Some(command));
    }
    for (key, tool) in [
        (Key::Num1, AnnotationTool::Rect),
        (Key::Num2, AnnotationTool::Arrow),
        (Key::Num3, AnnotationTool::Pen),
        (Key::Num4, AnnotationTool::Highlight),
        (Key::Num5, AnnotationTool::Mosaic),
        (Key::Num6, AnnotationTool::Text),
    ] {
        assert_eq!(press_key(&ctx, &mut session, key, Modifiers::NONE), None);
        assert_eq!(session.active_tool, Some(tool));
        assert_eq!(press_key(&ctx, &mut session, key, Modifiers::NONE), None);
        assert_eq!(session.active_tool, None);
    }
}

#[test]
fn scrolling_capture_takes_the_selected_region_and_refuses_what_it_cannot_keep() {
    let ctx = egui::Context::default();
    let mut session = make_test_session(&ctx, vec![], vec![], SnipMode::Interactive);
    let rect = ScreenRect {
        x: 20,
        y: 30,
        width: 120,
        height: 100,
    };
    session.finish_selection(rect);
    let press =
        |session: &mut SnipOverlaySession| press_key(&ctx, session, Key::S, Modifiers::NONE);
    assert_eq!(press(&mut session), Some(SnipCommand::ScrollCapture));
    let SnipOverlayResult::ScrollRequested(request) =
        session.finalize_command(SnipCommand::ScrollCapture)
    else {
        panic!("expected a scrolling capture request");
    };
    assert_eq!(request.region, rect);
    assert_eq!(request.monitor, session.capture.bounds());

    session.doc.push(crate::snip::annotate::AnnotationOp::Rect {
        from: ScreenPt { x: 30, y: 40 },
        to: ScreenPt { x: 60, y: 70 },
        color: session.active_color,
        stroke_px: 4.0,
    });
    assert_eq!(
        press(&mut session),
        None,
        "annotations cannot follow a scroll"
    );

    session.doc.undo();
    session.finish_selection(ScreenRect { height: 60, ..rect });
    assert_eq!(press(&mut session), None, "too short to stitch");
}

#[test]
fn nudge_clamps_and_drawing_suppresses_keyboard_commands() {
    let ctx = egui::Context::default();
    let mut session = make_test_session(&ctx, vec![], vec![], SnipMode::Interactive);
    let rect = ScreenRect {
        x: 4,
        y: 5,
        width: 120,
        height: 60,
    };
    session.finish_selection(rect);
    press_key(&ctx, &mut session, Key::ArrowLeft, Modifiers::SHIFT);
    press_key(&ctx, &mut session, Key::ArrowDown, Modifiers::NONE);
    assert_eq!(
        session.stage.selection_rect(),
        Some(ScreenRect { x: 0, y: 6, ..rect })
    );

    session.active_tool = Some(AnnotationTool::Pen);
    session.begin_tool_at(AnnotationTool::Pen, ScreenPt { x: 20, y: 30 });
    assert_eq!(
        press_key(&ctx, &mut session, Key::Enter, Modifiers::NONE),
        None
    );
    assert_eq!(session.handle_secondary_click(), None);
    assert!(session.in_progress.is_none());
    assert_eq!(session.active_tool, Some(AnnotationTool::Pen));
    assert_eq!(session.handle_secondary_click(), None);
    assert_eq!(session.active_tool, None);
    assert!(session.stage.is_adjusting());
    assert_eq!(session.handle_secondary_click(), None);
    assert_eq!(session.stage, OverlayStage::Idle);
    assert_eq!(session.handle_secondary_click(), Some(SnipCommand::Cancel));
}

#[test]
fn floating_controls_follow_selection_and_draft_state() {
    let ctx = egui::Context::default();
    let mut session = make_test_session(&ctx, vec![], vec![], SnipMode::Interactive);
    let render = |session: &mut SnipOverlaySession| {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(960.0, 540.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| assert!(session.render_canvas(ui).is_none()));
        out.textures_delta.clear();
    };
    render(&mut session);
    assert!(session.mode_bar.rect.is_some());
    session.finish_selection(session.capture.bounds());
    session.color_popover_open = true;
    render(&mut session);
    assert!(
        session.mode_bar.rect.is_some(),
        "top mode bar stays visible during adjusting to match preview"
    );
    assert!(session.actions_bar.rect.is_some());
    assert!(session.draw_bar.rect.is_some());
    assert!(session.color_popover.rect.is_some());
    session.begin_tool_at(AnnotationTool::Rect, ScreenPt { x: 40, y: 60 });
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        session.render_adjusting_toolbars(&ctx, Rect::NOTHING, ui.painter());
    });
    out.textures_delta.clear();
    assert!(session.actions_bar.rect.is_none());
    assert!(session.draw_bar.rect.is_none());
    assert!(session.color_popover.rect.is_none());

    // Dragging selection hides mode bar, rail, and actions bar (matches preview #ui.resizing).
    session.in_progress = None;
    session.stage = OverlayStage::Adjusting {
        rect: session.capture.bounds(),
        drag: Some(DragMode::Move {
            grab_x: 10,
            grab_y: 10,
            original: session.capture.bounds(),
        }),
    };
    let pointer_frame = |session: &mut SnipOverlaySession, pressed| {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(960., 540.))),
            events: vec![egui::Event::PointerButton {
                pos: Pos2::new(480., 270.),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| assert!(session.render_canvas(ui).is_none()));
    };
    pointer_frame(&mut session, true);
    assert!(session.mode_bar.rect.is_none());
    assert!(session.actions_bar.rect.is_none());
    assert!(session.draw_bar.rect.is_none());
    pointer_frame(&mut session, false);
    assert!(session.mode_bar.rect.is_some());
    assert!(session.actions_bar.rect.is_some());
    assert!(session.draw_bar.rect.is_some());
}

#[test]
fn hidden_and_active_overlay_builders_never_trigger_window_recreation() {
    let mut hidden = SnipOverlaySession::hidden_viewport_builder();
    let active = SnipOverlaySession::active_viewport_builder();

    let (cmds, recreate_to_active) = hidden.patch(active.clone());
    assert!(
        !recreate_to_active,
        "switching overlay viewport from hidden to active must never recreate the native window"
    );
    assert!(
        !cmds.iter().any(|c| matches!(
            c,
            ViewportCommand::OuterPosition(_) | ViewportCommand::InnerSize(_)
        )),
        "active overlay builder must not emit DPI-skewed winit OuterPosition/InnerSize commands"
    );

    let mut active_builder = active;
    let (hide_cmds, recreate_to_hidden) =
        active_builder.patch(SnipOverlaySession::hidden_viewport_builder());
    assert!(
        !recreate_to_hidden,
        "switching overlay viewport from active to hidden must never recreate the native window"
    );
    assert!(
        !hide_cmds
            .iter()
            .any(|c| matches!(c, ViewportCommand::InnerSize(_))),
        "hiding overlay must preserve HWND size so subsequent Alt+O triggers never jump"
    );
}

#[test]
fn gl_canvas_sync_check_tolerates_dpi_rounding_and_rejects_stale_sizes() {
    let expected = ScreenRect {
        x: -1080,
        y: 0,
        width: 3960,
        height: 1920,
    };
    let exact = Rect::from_min_size(Pos2::ZERO, Vec2::new(3960.0 / 1.25, 1920.0 / 1.25));
    assert!(is_gl_canvas_synced(exact, 1.25, expected));

    // Stale 1x1 or primary-only size must be rejected so overlay stays cloaked
    let stale_primary = Rect::from_min_size(Pos2::ZERO, Vec2::new(2880.0 / 1.75, 1800.0 / 1.75));
    assert!(!is_gl_canvas_synced(stale_primary, 1.25, expected));
    assert!(!is_gl_canvas_synced(stale_primary, 1.75, expected));
}

#[test]
fn overlay_styles_mark_tool_popup_and_strip_tileable_overlapped_flags() {
    let winit_default_style =
        WS_CAPTION.0 | WS_THICKFRAME.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0;
    let winit_default_ex = WS_EX_APPWINDOW.0;

    let (style, ex) = compute_overlay_window_styles(winit_default_style, winit_default_ex);
    assert_ne!(style & WS_POPUP.0, 0, "must set WS_POPUP");
    assert_eq!(style & WS_CAPTION.0, 0, "must clear WS_CAPTION");
    assert_eq!(style & WS_THICKFRAME.0, 0, "must clear WS_THICKFRAME");
    assert_eq!(style & WS_SYSMENU.0, 0, "must clear WS_SYSMENU");
    assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0, "must set WS_EX_TOOLWINDOW");
    assert_ne!(ex & WS_EX_TOPMOST.0, 0, "must set WS_EX_TOPMOST");
    assert_eq!(ex & WS_EX_APPWINDOW.0, 0, "must clear WS_EX_APPWINDOW");
}

#[test]
fn overlay_uv_maps_exact_physical_subregion_on_mixed_dpi_dual_monitors() {
    let virtual_desktop = ScreenRect {
        x: -1080,
        y: 0,
        width: 3960,
        height: 1920,
    };
    let full = compute_overlay_uv(virtual_desktop, virtual_desktop);
    assert_eq!(full, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)));

    // If OS temporarily clamped window to primary monitor (0, 0, 2880, 1800),
    // UV must start at 1080/3960 so Monitor 2 never bleeds onto Monitor 1.
    let primary_only = ScreenRect {
        x: 0,
        y: 0,
        width: 2880,
        height: 1800,
    };
    let sub = compute_overlay_uv(primary_only, virtual_desktop);
    assert!((sub.min.x - (1080.0 / 3960.0)).abs() < 1e-5);
    assert!((sub.max.x - 1.0).abs() < 1e-5);
    assert!((sub.min.y - 0.0).abs() < 1e-5);
    assert!((sub.max.y - (1800.0 / 1920.0)).abs() < 1e-5);
}

fn make_test_session(
    ctx: &egui::Context,
    monitors: Vec<ScreenRect>,
    windows: Vec<WindowCandidate>,
    mode: SnipMode,
) -> SnipOverlaySession {
    let bounds = ScreenRect {
        x: 0,
        y: 0,
        width: 320,
        height: 180,
    };
    let capture = VirtualScreenCapture {
        origin_x: bounds.x,
        origin_y: bounds.y,
        width: bounds.width,
        height: bounds.height,
        bgra: vec![0u8; (bounds.width * bounds.height * 4) as usize],
    };
    let mut session = SnipOverlaySession::new(ctx, capture, mode, RecordSettings::default());
    session.monitor_infos = monitors
        .iter()
        .enumerate()
        .map(|(i, &rect)| MonitorInfo {
            rect,
            hmonitor: (i + 1) as isize,
            dpi: 96,
        })
        .collect();
    session.monitors = monitors;
    session.windows = windows;
    session.window.bounds = bounds;
    session.active_idle_monitor = session.monitors.first().copied().unwrap_or(bounds);
    session.last_cursor_phys = ScreenPt { x: 50, y: 50 };
    session
}

#[test]
fn corner_drag_uses_press_and_release_positions_when_events_share_a_frame() {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for (start, end, released) in [
        (Pos2::ZERO, Pos2::ZERO, true),
        (Pos2::ZERO, Pos2::new(80.0, 60.0), false),
        (Pos2::new(319.0, 0.0), Pos2::new(239.0, 60.0), true),
    ] {
        let ctx = egui::Context::default();
        let mut session = make_test_session(&ctx, vec![], vec![], SnipMode::QuickCopy);
        let bounds = session.capture.bounds();
        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(320.0, 180.0));
        let mut events = vec![button(start, true), egui::Event::PointerMoved(end)];
        if released {
            events.push(button(end, false));
            events.push(egui::Event::PointerMoved(Pos2::new(150.0, 100.0)));
        }
        let raw = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut outcome = None;
        let mut out = ctx.run_ui(raw, |ui| {
            let response = ui.allocate_rect(canvas, Sense::click_and_drag());
            outcome = session.handle_pointer(ui.ctx(), &response, canvas, bounds, None);
        });
        out.textures_delta.clear();
        let command = match outcome {
            Some(KeyOutcome::Command(c)) => Some(c),
            _ => None,
        };
        if start == end {
            assert_eq!(command, None);
            assert_eq!(session.stage, OverlayStage::Idle);
            continue;
        }
        assert_eq!(
            session.stage.selection_rect(),
            Some(ScreenRect {
                x: start.x.min(end.x) as i32,
                y: 0,
                width: 80,
                height: 60,
            })
        );
        assert_eq!(command, released.then_some(SnipCommand::CopyImage));
    }
}

fn press_key(
    ctx: &egui::Context,
    session: &mut SnipOverlaySession,
    key: Key,
    modifiers: Modifiers,
) -> Option<SnipCommand> {
    match press_key_raw(ctx, session, key, modifiers) {
        Some(KeyOutcome::Command(c)) => Some(c),
        _ => None,
    }
}

fn press_key_raw(
    ctx: &egui::Context,
    session: &mut SnipOverlaySession,
    key: Key,
    modifiers: Modifiers,
) -> Option<KeyOutcome> {
    let mut outcome = None;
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
    let mut out = ctx.run_ui(raw, |ui| {
        outcome = session.handle_keyboard(ui.ctx());
        let _ = render_capture_mode_bar(
            ui,
            session.intent,
            session.capture_shape,
            session.monitors.len().max(1),
            &session.record_settings,
            session.record_settings_open,
            None,
        );
    });
    out.textures_delta.clear();
    outcome
}

#[test]
fn tab_cycles_capture_modes_without_auto_locking_single_monitor_fullscreen() {
    let ctx = egui::Context::default();
    let mon = ScreenRect {
        x: 0,
        y: 0,
        width: 320,
        height: 180,
    };
    let mut session = make_test_session(&ctx, vec![mon], vec![], SnipMode::QuickCopy);
    assert_eq!(session.capture_shape, CaptureShape::Area);

    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::Window);
    assert_eq!(session.stage, OverlayStage::Idle);
    assert_eq!(
        ctx.memory(|m| m.focused()),
        None,
        "Tab must not move egui keyboard focus onto mode-bar buttons"
    );

    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::FullScreen);
    assert_eq!(session.stage, OverlayStage::Idle);

    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::ALT),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::FullScreen);

    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::Area);

    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::SHIFT),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::FullScreen);
    assert_eq!(
        press_key(&ctx, &mut session, Key::Enter, Modifiers::NONE),
        Some(SnipCommand::CopyImage)
    );
    assert_eq!(session.stage.selection_rect(), Some(mon));
}

#[test]
fn tab_includes_all_displays_on_multi_monitor_and_enter_captures_window() {
    let ctx = egui::Context::default();
    let mon1 = ScreenRect {
        x: 0,
        y: 0,
        width: 160,
        height: 180,
    };
    let mon2 = ScreenRect {
        x: 160,
        y: 0,
        width: 160,
        height: 180,
    };
    let win = WindowCandidate {
        hwnd: 101,
        rect: ScreenRect {
            x: 20,
            y: 20,
            width: 100,
            height: 80,
        },
        title: "Editor".to_string(),
    };
    let mut session = make_test_session(
        &ctx,
        vec![mon1, mon2],
        vec![win.clone()],
        SnipMode::Interactive,
    );

    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::Window);
    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::FullScreen);
    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::AllDisplays);
    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::Area);

    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::Window);
    assert_eq!(
        press_key(&ctx, &mut session, Key::Enter, Modifiers::NONE),
        None
    );
    assert_eq!(session.stage.selection_rect(), Some(win.rect));
}

#[test]
fn double_click_inside_selection_across_frames_copies_image() {
    let ctx = egui::Context::default();
    let mut session = make_test_session(&ctx, vec![], vec![], SnipMode::Interactive);
    let bounds = session.capture.bounds();
    let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(320.0, 180.0));
    let sel = ScreenRect {
        x: 40,
        y: 30,
        width: 120,
        height: 90,
    };
    session.stage = OverlayStage::Adjusting {
        rect: sel,
        drag: None,
    };
    let pos = Pos2::new(100.0, 75.0);
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };

    let mut last_outcome = None;
    for (frame_idx, pressed) in [true, false, true, false].into_iter().enumerate() {
        let raw = egui::RawInput {
            time: Some(frame_idx as f64 * 0.05),
            events: vec![egui::Event::PointerMoved(pos), button(pressed)],
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let response = ui.allocate_rect(canvas, Sense::click_and_drag());
            last_outcome = session.handle_pointer(ui.ctx(), &response, canvas, bounds, Some(pos));
        });
        out.textures_delta.clear();
    }
    assert!(matches!(
        last_outcome,
        Some(KeyOutcome::Command(SnipCommand::CopyImage))
    ));
}

#[test]
fn noop_undo_and_redo_do_not_bump_doc_revision() {
    let ctx = egui::Context::default();
    let mut session = make_test_session(&ctx, vec![], vec![], SnipMode::Interactive);
    session.stage = OverlayStage::Adjusting {
        rect: ScreenRect {
            x: 20,
            y: 20,
            width: 100,
            height: 80,
        },
        drag: None,
    };
    let start_rev = session.doc_revision;
    press_key(&ctx, &mut session, Key::Z, Modifiers::CTRL);
    press_key(&ctx, &mut session, Key::Y, Modifiers::CTRL);
    assert_eq!(session.doc_revision, start_rev);

    session.doc.push(AnnotationOp::Rect {
        from: ScreenPt { x: 25, y: 25 },
        to: ScreenPt { x: 60, y: 60 },
        color: PALETTE[0],
        stroke_px: 3.0,
    });
    assert!(session.doc.undo());
    assert!(session.doc.is_empty());
    assert!(session.doc.can_redo());
    assert_eq!(session.handle_secondary_click(), None);
    assert_eq!(session.stage, OverlayStage::Idle);
    assert!(
        !session.doc.can_redo(),
        "resetting selection must clear stale redo history"
    );
}

#[test]
fn switching_between_still_and_record_preserves_selection_and_clears_tools() {
    let ctx = egui::Context::default();
    let mon1 = ScreenRect {
        x: 0,
        y: 0,
        width: 160,
        height: 180,
    };
    let mon2 = ScreenRect {
        x: 160,
        y: 0,
        width: 160,
        height: 180,
    };
    let bounds = ScreenRect {
        x: 0,
        y: 0,
        width: 320,
        height: 180,
    };
    let mut session = make_test_session(&ctx, vec![mon1, mon2], vec![], SnipMode::Interactive);
    session.capture_shape = CaptureShape::AllDisplays;
    session.active_tool = Some(AnnotationTool::Arrow);
    let sel = ScreenRect {
        x: 40,
        y: 30,
        width: 150,
        height: 90,
    };
    session.stage = OverlayStage::Adjusting {
        rect: sel,
        drag: None,
    };
    assert!(session.settled_selection().is_some());

    // Press R in Still Adjusting -> switches to Record, clears tool, converts AllDisplays -> FullScreen, clamps to mon1
    assert!(press_key_raw(&ctx, &mut session, Key::R, Modifiers::NONE).is_none());
    assert!(session.is_record_intent());
    assert_eq!(session.active_tool, None);
    assert_eq!(session.capture_shape, CaptureShape::FullScreen);
    assert_eq!(
        session.stage.selection_rect(),
        Some(ScreenRect {
            x: 40,
            y: 30,
            width: 120,
            height: 90,
        })
    );
    assert_eq!(
        session.settled_selection(),
        None,
        "image prefetch must be disabled in Record intent"
    );

    // Switching back to Still preserves the selection
    session.set_intent(OverlayIntent::Still, bounds);
    assert!(!session.is_record_intent());
    assert_eq!(
        session.stage.selection_rect(),
        Some(ScreenRect {
            x: 40,
            y: 30,
            width: 120,
            height: 90,
        })
    );
}

#[test]
fn tab_in_record_intent_skips_all_displays_on_multi_monitor() {
    let ctx = egui::Context::default();
    let mon1 = ScreenRect {
        x: 0,
        y: 0,
        width: 160,
        height: 180,
    };
    let mon2 = ScreenRect {
        x: 160,
        y: 0,
        width: 160,
        height: 180,
    };
    let mut session = make_test_session(&ctx, vec![mon1, mon2], vec![], SnipMode::Record);
    assert!(session.is_record_intent());
    assert_eq!(session.capture_shape, CaptureShape::Area);

    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::Window);
    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::FullScreen);
    assert_eq!(
        press_key(&ctx, &mut session, Key::Tab, Modifiers::NONE),
        None
    );
    assert_eq!(session.capture_shape, CaptureShape::Area);
}

#[test]
fn record_window_click_never_falls_back_to_monitor_and_builds_targets() {
    let ctx = egui::Context::default();
    let mon = ScreenRect {
        x: 0,
        y: 0,
        width: 320,
        height: 180,
    };
    let win = WindowCandidate {
        hwnd: 777,
        rect: ScreenRect {
            x: 20,
            y: 20,
            width: 120,
            height: 90,
        },
        title: "Demo App".to_string(),
    };
    let mut session = make_test_session(&ctx, vec![mon], vec![win.clone()], SnipMode::Record);
    session.capture_shape = CaptureShape::Window;

    // Cursor outside any window -> must NOT lock monitor!
    session.last_cursor_phys = ScreenPt { x: 250, y: 150 };
    assert!(
        session
            .try_click_shape_target(session.last_cursor_phys, mon)
            .is_none()
    );
    assert_eq!(session.stage, OverlayStage::Idle);
    assert!(session.record_hint.is_some());

    // Cursor inside window -> locks window and builds RecordTarget::Window
    session.last_cursor_phys = ScreenPt { x: 50, y: 50 };
    assert!(
        session
            .try_click_shape_target(session.last_cursor_phys, mon)
            .is_none()
    );
    assert_eq!(session.stage.selection_rect(), Some(win.rect));
    let req = session
        .build_record_request(mon)
        .expect("window record request");
    assert_eq!(
        req.target,
        RecordTarget::Window {
            hwnd: 777,
            title: "Demo App".to_string(),
            initial_rect: win.rect,
            monitor_rect: mon,
        }
    );

    // Switching Record -> Still -> Record without editing geometry preserves Window target (A8)
    session.set_intent(OverlayIntent::Still, mon);
    session.set_intent(OverlayIntent::Record, mon);
    let req_after_toggle = session
        .build_record_request(mon)
        .expect("preserved window target");
    assert_eq!(
        req_after_toggle.target,
        RecordTarget::Window {
            hwnd: 777,
            title: "Demo App".to_string(),
            initial_rect: win.rect,
            monitor_rect: mon,
        }
    );

    // Clicking empty desktop while window is locked does NOT silently turn Window into Area (A8)
    assert!(
        session
            .try_click_shape_target(ScreenPt { x: 280, y: 150 }, mon)
            .is_none()
    );
    let req_after_miss = session
        .build_record_request(mon)
        .expect("still window target");
    assert!(matches!(
        req_after_miss.target,
        RecordTarget::Window { hwnd: 777, .. }
    ));

    // Too-small area (< 64px) is rejected rather than silently expanding beyond selection
    let too_small = ScreenRect {
        x: 10,
        y: 10,
        width: 101,
        height: 31,
    };
    assert!(session.build_record_target(too_small, mon).is_none());

    // Valid odd-dimension area floors to even dimensions on the target monitor
    let odd_area = ScreenRect {
        x: 10,
        y: 10,
        width: 101,
        height: 75,
    };
    let target = session
        .build_record_target(odd_area, mon)
        .expect("area record target");
    assert_eq!(
        target,
        RecordTarget::Area {
            hmonitor: 1,
            monitor_rect: mon,
            crop_phys: ScreenRect {
                x: 10,
                y: 10,
                width: 100,
                height: 74,
            },
        }
    );

    // Fullscreen click locks Display target
    session.stage = OverlayStage::Idle;
    session.capture_shape = CaptureShape::FullScreen;
    assert!(
        session
            .try_click_shape_target(ScreenPt { x: 50, y: 50 }, mon)
            .is_none()
    );
    let mon_req = session
        .build_record_request(mon)
        .expect("display record request");
    assert_eq!(
        mon_req.target,
        RecordTarget::Display {
            hmonitor: 1,
            monitor_rect: mon,
        }
    );
}

#[test]
fn clamped_handle_center_keeps_full_monitor_handles_off_second_monitor() {
    let mon1 = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1920.0, 1080.0));
    let half_w = 5.9;
    let half_h = 5.9;
    for handle in [ResizeHandle::Ne, ResizeHandle::E, ResizeHandle::Se] {
        let c = clamped_handle_center(handle, mon1, mon1, half_w, half_h);
        assert!(
            c.x + half_w <= mon1.right() + 0.01,
            "handle {handle:?} bled past mon1 right edge: x={}, right={}",
            c.x,
            mon1.right()
        );
        assert!(c.y - half_h >= mon1.top() - 0.01);
        assert!(c.y + half_h <= mon1.bottom() + 0.01);
    }
}

#[test]
fn clamped_keyboard_nudge_preserves_locked_window_until_moved() {
    let ctx = egui::Context::default();
    let mon = ScreenRect {
        x: 0,
        y: 0,
        width: 320,
        height: 180,
    };
    let win = WindowCandidate {
        hwnd: 888,
        rect: ScreenRect {
            x: 0,
            y: 20,
            width: 120,
            height: 90,
        },
        title: "Left-Aligned App".to_string(),
    };
    let mut session = make_test_session(&ctx, vec![mon], vec![win.clone()], SnipMode::Record);
    session.capture_shape = CaptureShape::Window;
    session.last_cursor_phys = ScreenPt { x: 40, y: 50 };
    assert!(
        session
            .try_click_shape_target(session.last_cursor_phys, mon)
            .is_none()
    );

    // Pressing Left at the left edge is a clamped no-op -> must preserve RecordTarget::Window.
    assert!(press_key_raw(&ctx, &mut session, Key::ArrowLeft, Modifiers::NONE).is_none());
    let req_clamped = session
        .build_record_request(mon)
        .expect("window target must survive clamped nudge");
    assert!(matches!(
        req_clamped.target,
        RecordTarget::Window { hwnd: 888, .. }
    ));

    // Pressing Right actually moves the rect -> converts cleanly to RecordTarget::Area.
    assert!(press_key_raw(&ctx, &mut session, Key::ArrowRight, Modifiers::NONE).is_none());
    let req_moved = session
        .build_record_request(mon)
        .expect("moved selection should build area target");
    assert!(matches!(req_moved.target, RecordTarget::Area { .. }));
}

#[test]
fn record_area_in_monitor_gap_returns_none_instead_of_zero_hmonitor() {
    let ctx = egui::Context::default();
    let mon1 = ScreenRect {
        x: 0,
        y: 0,
        width: 120,
        height: 180,
    };
    let mon2 = ScreenRect {
        x: 200,
        y: 0,
        width: 120,
        height: 180,
    };
    let mut session = make_test_session(&ctx, vec![mon1, mon2], vec![], SnipMode::Record);
    let gap_rect = ScreenRect {
        x: 125,
        y: 20,
        width: 70,
        height: 70,
    };
    session.stage = OverlayStage::Adjusting {
        rect: gap_rect,
        drag: None,
    };
    assert!(
        session
            .build_record_request(session.capture.bounds())
            .is_none()
    );
    assert_eq!(
        session.record_hint.as_deref(),
        Some("Selection must overlap a display")
    );
}

#[test]
fn mode_bar_shape_events_from_adjusting_preserve_area_and_reset_for_window_pick() {
    let ctx = egui::Context::default();
    let mon1 = ScreenRect {
        x: 0,
        y: 0,
        width: 160,
        height: 180,
    };
    let mon2 = ScreenRect {
        x: 160,
        y: 0,
        width: 160,
        height: 180,
    };
    let bounds = ScreenRect {
        x: 0,
        y: 0,
        width: 320,
        height: 180,
    };
    let mut session = make_test_session(&ctx, vec![mon1, mon2], vec![], SnipMode::Interactive);
    let sel = ScreenRect {
        x: 20,
        y: 20,
        width: 100,
        height: 80,
    };
    session.finish_selection(sel);
    session.active_tool = Some(AnnotationTool::Arrow);

    let mut cmd = None;
    let mut delay = None;
    session.handle_mode_bar_event(
        ModeBarEvent::SelectShape(CaptureShape::Area),
        bounds,
        &mut cmd,
        &mut delay,
    );
    assert_eq!(session.stage.selection_rect(), Some(sel));
    assert_eq!(session.capture_shape, CaptureShape::Area);

    session.handle_mode_bar_event(
        ModeBarEvent::SelectShape(CaptureShape::Window),
        bounds,
        &mut cmd,
        &mut delay,
    );
    assert_eq!(session.stage, OverlayStage::Idle);
    assert_eq!(session.capture_shape, CaptureShape::Window);
    assert_eq!(session.active_tool, None);

    session.handle_mode_bar_event(
        ModeBarEvent::CaptureAllDisplays,
        bounds,
        &mut cmd,
        &mut delay,
    );
    assert_eq!(session.capture_shape, CaptureShape::AllDisplays);
    assert_eq!(session.stage.selection_rect(), Some(bounds));
}

#[test]
fn record_setup_shows_top_bar_and_confirm_bar_only() {
    let ctx = egui::Context::default();
    let mut session = make_test_session(&ctx, vec![], vec![], SnipMode::Record);
    session.finish_selection(ScreenRect {
        x: 40,
        y: 30,
        width: 160,
        height: 100,
    });
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(960.0, 540.0))),
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| assert!(session.render_canvas(ui).is_none()));
    out.textures_delta.clear();

    assert!(session.mode_bar.rect.is_some());
    assert!(session.record_confirm_bar.rect.is_some());
    assert!(session.actions_bar.rect.is_none());
    assert!(session.draw_bar.rect.is_none());
    assert!(session.color_popover.rect.is_none());
}

#[test]
fn palette_matches_six_preview_inks() {
    assert_eq!(PALETTE.len(), 6);
    assert_eq!(PALETTE[0], [255, 77, 46, 255]); // #ff4d2e
    assert_eq!(PALETTE[5], [17, 17, 19, 255]); // #111113
}

#[test]
fn overlay_bars_keep_spacing_at_common_dpi_scales_and_short_heights() {
    for scale in [1., 1.25, 1.5, 2.] {
        let ctx = egui::Context::default();
        crate::ui::theme::apply_theme(&ctx);
        ctx.set_pixels_per_point(scale);
        let mut session = make_test_session(&ctx, vec![], vec![], SnipMode::Interactive);
        session.finish_selection(session.capture.bounds());
        for height in [560., 320.] {
            let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(996., height));
            for _ in 0..4 {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        assert!(session.render_canvas(ui).is_none());
                    },
                );
                out.textures_delta.clear();
            }
            let bars = [
                session.mode_bar.rect.unwrap(),
                session.draw_bar.rect.unwrap(),
                session.actions_bar.rect.unwrap(),
            ];
            for (idx, r) in bars.iter().enumerate() {
                assert!(
                    screen.shrink(6.).contains_rect(*r),
                    "outside monitor at {scale}: {bars:?}"
                );
                assert!(
                    bars[..idx].iter().all(|bar| !bar.expand(3.).intersects(*r)),
                    "overlap at {scale}: {bars:?}"
                );
            }
            assert!((bars[0].height() - 40.).abs() < 1.5);
            assert!((bars[2].height() - 40.).abs() < 1.5);
        }
    }
}

#[test]
fn mixed_dpi_secondary_monitor_scales_overlay_bars_to_its_own_dpi_and_hits_buttons() {
    let ctx = egui::Context::default();
    crate::ui::theme::apply_theme(&ctx);

    let mon1 = ScreenRect {
        x: 0,
        y: 0,
        width: 2880,
        height: 1800,
    };
    let mon2 = ScreenRect {
        x: -1080,
        y: 0,
        width: 1080,
        height: 1920,
    };
    let bounds = ScreenRect {
        x: -1080,
        y: 0,
        width: 3960,
        height: 1920,
    };
    // Tiny dummy buffer; only bounds and monitor DPIs matter for layout and hit-testing.
    let capture = VirtualScreenCapture {
        origin_x: bounds.x,
        origin_y: bounds.y,
        width: 16,
        height: 16,
        bgra: vec![0u8; 16 * 16 * 4],
    };
    let mut session = SnipOverlaySession::new(
        &ctx,
        capture,
        SnipMode::Interactive,
        RecordSettings::default(),
    );
    session.monitor_infos = vec![
        MonitorInfo {
            rect: mon1,
            hmonitor: 1,
            dpi: 168, // 175%
        },
        MonitorInfo {
            rect: mon2,
            hmonitor: 2,
            dpi: 120, // 125%
        },
    ];
    session.monitors = vec![mon1, mon2];
    session.window.bounds = bounds;
    session.active_idle_monitor = mon2;

    let overlay_ppp = 1.75_f32;
    let canvas = Rect::from_min_size(
        Pos2::ZERO,
        Vec2::new(
            bounds.width as f32 / overlay_ppp,
            bounds.height as f32 / overlay_ppp,
        ),
    );
    let mon2_canvas = Rect::from_min_size(
        Pos2::ZERO,
        Vec2::new(
            mon2.width as f32 / overlay_ppp,
            mon2.height as f32 / overlay_ppp,
        ),
    );
    let mon1_canvas = Rect::from_min_size(
        Pos2::new(mon2.width as f32 / overlay_ppp, 0.0),
        Vec2::new(
            mon1.width as f32 / overlay_ppp,
            mon1.height as f32 / overlay_ppp,
        ),
    );

    let make_input = |events: Vec<egui::Event>| {
        let mut raw = egui::RawInput {
            screen_rect: Some(canvas),
            events,
            ..Default::default()
        };
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(overlay_ppp);
        raw
    };

    // Selection on Monitor 2 (125% DPI) inside a 175% spanning overlay window.
    session.finish_selection(ScreenRect {
        x: -960,
        y: 300,
        width: 840,
        height: 600,
    });
    for _ in 0..4 {
        let mut out = ctx.run_ui(make_input(vec![]), |ui| {
            assert!(session.render_canvas(ui).is_none());
        });
        out.textures_delta.clear();
    }

    let mode_r = session.mode_bar.rect.unwrap();
    let draw_r = session.draw_bar.rect.unwrap();
    let actions_r = session.actions_bar.rect.unwrap();

    // Every bar stays strictly on Monitor 2 and none overlap.
    for (idx, r) in [mode_r, draw_r, actions_r].iter().enumerate() {
        assert!(
            mon2_canvas.contains_rect(*r),
            "bar {idx} escaped Monitor 2: {r:?} vs {mon2_canvas:?}"
        );
    }
    assert!(
        !draw_r.expand(2.0).intersects(actions_r),
        "draw rail {draw_r:?} overlapped actions bar {actions_r:?} on Monitor 2"
    );

    // Physical height must match 40 DIPs * 1.25 = 50 px (NOT 40 * 1.75 = 70 px).
    let mode_phys_h = mode_r.height() * overlay_ppp;
    let actions_phys_h = actions_r.height() * overlay_ppp;
    assert!(
        (mode_phys_h - 50.0).abs() < 2.0,
        "expected Monitor 2 mode bar ~50px tall, got {mode_phys_h}"
    );
    assert!(
        (actions_phys_h - 50.0).abs() < 2.0,
        "expected Monitor 2 actions bar ~50px tall, got {actions_phys_h}"
    );
    assert!(
        actions_r.width() * overlay_ppp < 820.0,
        "Monitor 2 actions bar should not inflate to 1.75x (~1030px), got {}px",
        actions_r.width() * overlay_ppp
    );

    // Clicking the rightmost button (Close) on the scaled mode bar must hit-test accurately.
    let close_click = Pos2::new(mode_r.right() - 14.0, mode_r.center().y);
    let mut click_result = None;
    let mut out = ctx.run_ui(
        make_input(vec![
            egui::Event::PointerMoved(close_click),
            egui::Event::PointerButton {
                pos: close_click,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: close_click,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ]),
        |ui| {
            click_result = session.render_canvas(ui);
        },
    );
    out.textures_delta.clear();
    assert!(
        matches!(click_result, Some(SnipOverlayResult::Cancelled)),
        "clicking Close on Monitor 2's transformed mode bar must cancel the overlay"
    );

    // Selection on Monitor 1 (175% DPI) keeps full native 1.75x size (~70px tall).
    session.finish_selection(ScreenRect {
        x: 400,
        y: 300,
        width: 1000,
        height: 600,
    });
    for _ in 0..4 {
        let mut out = ctx.run_ui(make_input(vec![]), |ui| {
            assert!(session.render_canvas(ui).is_none());
        });
        out.textures_delta.clear();
    }
    let mon1_mode_r = session.mode_bar.rect.unwrap();
    assert!(mon1_canvas.contains_rect(mon1_mode_r));
    let mon1_phys_h = mon1_mode_r.height() * overlay_ppp;
    assert!(
        (mon1_phys_h - 70.0).abs() < 2.0,
        "expected Monitor 1 mode bar ~70px tall, got {mon1_phys_h}"
    );
}

#[test]
fn inline_text_editor_matches_committed_font_size_on_higher_dpi_secondary_monitor() {
    let ctx = egui::Context::default();
    crate::ui::theme::apply_theme(&ctx);

    let mon1 = ScreenRect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    let mon2 = ScreenRect {
        x: 1920,
        y: 0,
        width: 1920,
        height: 1080,
    };
    let bounds = ScreenRect {
        x: 0,
        y: 0,
        width: 3840,
        height: 1080,
    };
    let capture = VirtualScreenCapture {
        origin_x: bounds.x,
        origin_y: bounds.y,
        width: 16,
        height: 16,
        bgra: vec![0u8; 16 * 16 * 4],
    };
    let mut session = SnipOverlaySession::new(
        &ctx,
        capture,
        SnipMode::Interactive,
        RecordSettings::default(),
    );
    session.monitor_infos = vec![
        MonitorInfo {
            rect: mon1,
            hmonitor: 1,
            dpi: 96, // 100% overlay window DPI
        },
        MonitorInfo {
            rect: mon2,
            hmonitor: 2,
            dpi: 192, // 200% secondary monitor DPI -> ui_scale = 2.0
        },
    ];
    session.monitors = vec![mon1, mon2];
    session.window.bounds = bounds;
    session.active_idle_monitor = mon2;
    session.stroke_size = StrokeSize::Thin; // font_px = 16.0
    session.finish_selection(ScreenRect {
        x: 2040,
        y: 120,
        width: 800,
        height: 500,
    });
    session.pending_text = Some(PendingText {
        pos: ScreenPt { x: 2120, y: 220 },
        text: "Hello DPI".to_string(),
        focus_requested: true,
    });

    let canvas = Rect::from_min_size(
        Pos2::ZERO,
        Vec2::new(bounds.width as f32, bounds.height as f32),
    );
    let make_input = |events: Vec<egui::Event>| {
        let mut raw = egui::RawInput {
            screen_rect: Some(canvas),
            events,
            ..Default::default()
        };
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(1.0);
        raw
    };

    fn find_text_font_size_in_shape(shape: &egui::epaint::Shape, needle: &str) -> Option<f32> {
        match shape {
            egui::epaint::Shape::Text(t) if t.galley.text() == needle => {
                t.galley.job.sections.first().map(|s| s.format.font_id.size)
            }
            egui::epaint::Shape::Vec(shapes) => shapes
                .iter()
                .find_map(|s| find_text_font_size_in_shape(s, needle)),
            _ => None,
        }
    }

    let find_text_font_size = |out: &egui::FullOutput, needle: &str| -> Option<f32> {
        out.shapes
            .iter()
            .find_map(|item| find_text_font_size_in_shape(&item.shape, needle))
    };

    // Warm up one frame so the floating Area finishes its initial sizing pass.
    let mut warmup = ctx.run_ui(make_input(vec![]), |ui| {
        assert!(session.render_canvas(ui).is_none());
    });
    warmup.textures_delta.clear();

    let mut edit_out = ctx.run_ui(make_input(vec![]), |ui| {
        assert!(session.render_canvas(ui).is_none());
    });
    edit_out.textures_delta.clear();
    let editing_size =
        find_text_font_size(&edit_out, "Hello DPI").expect("expected editable text shape");

    session.commit_pending_text();

    let mut committed_out = ctx.run_ui(make_input(vec![]), |ui| {
        assert!(session.render_canvas(ui).is_none());
    });
    committed_out.textures_delta.clear();
    let committed_size =
        find_text_font_size(&committed_out, "Hello DPI").expect("expected committed text shape");

    assert_eq!(editing_size, 16.0);
    assert_eq!(committed_size, 16.0);
}
