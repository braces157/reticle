use super::*;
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
    assert!(session.mode_bar.rect.is_none());
    assert!(session.actions_bar.rect.is_some());
    assert!(session.draw_bar.rect.is_some());
    assert!(session.color_popover.rect.is_some());
    session.begin_tool_at(AnnotationTool::Rect, ScreenPt { x: 40, y: 60 });
    session.render_adjusting_toolbars(&ctx, Rect::NOTHING);
    assert!(session.actions_bar.rect.is_none());
    assert!(session.draw_bar.rect.is_none());
    assert!(session.color_popover.rect.is_none());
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
    let mut session = SnipOverlaySession::new(ctx, capture, mode);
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
        let mut command = None;
        let mut out = ctx.run_ui(raw, |ui| {
            let response = ui.allocate_rect(canvas, Sense::click_and_drag());
            command = session.handle_pointer(ui.ctx(), &response, canvas, bounds, None);
        });
        out.textures_delta.clear();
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
    let mut cmd = None;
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
        cmd = session.handle_keyboard(ui.ctx());
        let _ = render_capture_mode_bar(ui, session.capture_shape, session.monitors.len().max(1));
    });
    out.textures_delta.clear();
    cmd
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

    let mut last_cmd = None;
    for (frame_idx, pressed) in [true, false, true, false].into_iter().enumerate() {
        let raw = egui::RawInput {
            time: Some(frame_idx as f64 * 0.05),
            events: vec![egui::Event::PointerMoved(pos), button(pressed)],
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let response = ui.allocate_rect(canvas, Sense::click_and_drag());
            last_cmd = session.handle_pointer(ui.ctx(), &response, canvas, bounds, Some(pos));
        });
        out.textures_delta.clear();
    }
    assert_eq!(last_cmd, Some(SnipCommand::CopyImage));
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
