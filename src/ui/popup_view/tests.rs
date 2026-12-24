use super::quick_ask::{QUICK_ASK_PREVIEW_MAX_H, QUICK_ASK_PREVIEW_MAX_W, fit_preview_size};
use super::*;
use crate::config::AppConfig;
use crate::ui::UiEvent;
use crate::ui::popup::{
    POPUP_WIDTH, QUICK_ASK_HEIGHT_MAX, QUICK_ASK_POPUP_WIDTH, build_quick_ask_preview,
};
use crate::ui::tray::TrayController;
use std::sync::{Arc, OnceLock, mpsc};

fn test_popup_with_error(ctx: &egui::Context) -> (SnipPopupApp, ()) {
    let (tx, rx) = mpsc::channel::<UiEvent>();
    let slot = Arc::new(OnceLock::new());
    let _ = slot.set(ctx.clone());
    let mut app = SnipPopupApp::with_context(
        ctx,
        AppConfig::default(),
        std::env::temp_dir().join("snip-ui-test-config.json"),
        tx,
        rx,
        slot,
        TrayController::noop(),
    );
    app.content = PopupContent::Error {
        title: "API Key Required".to_string(),
        message: "Explain Code requires a BYOK API key in config.json".to_string(),
    };
    (app, ())
}

fn run_frame(ctx: &egui::Context, app: &mut SnipPopupApp, input: egui::RawInput) {
    let mut out = ctx.run_ui(input, |ui| render_popup(app, ui, &ctx.clone()));
    out.textures_delta.clear();
}

fn simulate_click(ctx: &egui::Context, app: &mut SnipPopupApp, pos: Pos2) {
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 176.0));
    let mut down = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    down.events.push(egui::Event::PointerMoved(pos));
    down.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    run_frame(ctx, app, down);

    let mut up = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    up.events.push(egui::Event::PointerMoved(pos));
    up.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    run_frame(ctx, app, up);
}

#[test]
fn header_pin_and_close_buttons_are_clickable_and_not_blocked_by_header_drag() {
    let ctx = egui::Context::default();
    let (mut app, _rt) = test_popup_with_error(&ctx);
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 176.0));

    let init = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    run_frame(&ctx, &mut app, init);
    assert!(!app.pinned);

    let pin_pos = Pos2::new(POPUP_WIDTH - 10.0 - 32.0 - 8.0 - 16.0, HEADER_HEIGHT * 0.5);
    simulate_click(&ctx, &mut app, pin_pos);
    assert!(app.pinned, "Pin button click must toggle pinned=true");

    let close_pos = Pos2::new(POPUP_WIDTH - 10.0 - 16.0, HEADER_HEIGHT * 0.5);
    simulate_click(&ctx, &mut app, close_pos);
    assert!(
        matches!(app.content, PopupContent::Hidden),
        "Close (×) button click must hide popup"
    );
}

#[test]
fn ocr_view_renders_inline_editor_and_supports_smart_format_join_and_reset() {
    let ctx = egui::Context::default();
    let (mut app, _rt) = test_popup_with_error(&ctx);
    let raw = "Hello   wor-\nld ,\nnext line .";
    app.content = PopupContent::Ocr {
        ocr_request_id: 1,
        text: raw.to_string(),
        raw_text: raw.to_string(),
        format_kind: None,
        format_badge: None,
        ai_enhancing: false,
        local_ocr_pending: false,
        pending_ai_error: None,
        user_edited: false,
        is_formatted_view: false,
    };
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 240.0));
    run_frame(
        &ctx,
        &mut app,
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
    );

    app.apply_smart_format_ocr(&ctx);
    match &app.content {
        PopupContent::Ocr {
            text,
            format_badge,
            is_formatted_view,
            ..
        } => {
            assert_eq!(text, "Hello world, next line.");
            assert_eq!(*format_badge, Some("Prose"));
            assert!(*is_formatted_view);
        }
        _ => panic!("expected Ocr content"),
    }

    run_frame(
        &ctx,
        &mut app,
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
    );
    app.reset_ocr_text(&ctx);
    match &app.content {
        PopupContent::Ocr {
            text,
            format_badge,
            is_formatted_view,
            ..
        } => {
            assert_eq!(text, raw);
            assert_eq!(*format_badge, None);
            assert!(!*is_formatted_view);
        }
        _ => panic!("expected Ocr content"),
    }
}

#[test]
fn detects_code_language_and_human_language_names() {
    assert_eq!(language_display_name("ja"), "Japanese");
    assert_eq!(language_display_name("en"), "English");
    assert_eq!(language_display_name("auto"), "Auto");
    assert_eq!(
        detect_code_language("Intro\n```rust\nlet x = 1;\n```").map(|(l, _)| l),
        Some("Rust")
    );
    assert_eq!(short_provider_display("OpenRouter · Claude"), "Claude");
}

#[test]
fn explain_long_bullets_wrap_within_popup_width() {
    let ctx = egui::Context::default();
    let (mut app, _rt) = test_popup_with_error(&ctx);
    app.active_action = SnipAction::ExplainCode;
    app.content = PopupContent::Result {
            output: crate::providers::SnipOutput {
                primary_text: "\
**What it does**: Reports that a `wincast` instance was stopped.\n\
\n\
**How it works**:\n\
- Terminated the running `wincast` process with PID `35316` and verified clean shutdown.\n\
- Compared it with the startup target `C:\\Users\\PC\\Desktop\\very-long-folder-name\\wincast.exe` before replacing.\n\
- The startup entry still launches the stale binary until the Desktop copy is overwritten."
                    .to_string(),
                original_text: None,
                detected_language: None,
                provider_label: "OpenAI (hy4flash)".to_string(),
                warning: None,
                is_markdown: true,
            },
            is_streaming: false,
        };

    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 520.0));
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
        |ui| render_popup(&mut app, ui, &ctx.clone()),
    );
    out.textures_delta.clear();

    let max_shape_right = out
        .shapes
        .iter()
        .map(|s| s.shape.visual_bounding_rect().right())
        .fold(0.0f32, f32::max);
    assert!(
        max_shape_right <= POPUP_WIDTH + 1.0,
        "wrapped markdown bullets and follow-up bar must stay within POPUP_WIDTH ({POPUP_WIDTH}px), got max right={max_shape_right:.1}px"
    );
    assert!(
        app.current_height > 290.0,
        "multi-line wrapped bullets should expand popup height beyond single-line height, got {:.1}",
        app.current_height
    );
}

#[test]
fn quick_ask_focuses_input_on_frame_one_and_distinguishes_enter_vs_shift_enter() {
    let ctx = egui::Context::default();
    let (mut app, _rt) = test_popup_with_error(&ctx);
    app.content = PopupContent::QuickAsk(QuickAskState::new(None, None));
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 220.0));

    run_frame(
        &ctx,
        &mut app,
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
    );
    let focused_id = ctx.memory(|m| m.focused());
    assert!(
        focused_id.is_some(),
        "Quick Ask TextEdit must receive focus on frame 1"
    );

    if let PopupContent::QuickAsk(state) = &mut app.content {
        state.draft = "line1".to_string();
    }
    let mut shift_enter = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    shift_enter.events.push(egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::SHIFT,
    });
    run_frame(&ctx, &mut app, shift_enter);
    match &app.content {
        PopupContent::QuickAsk(state) => {
            assert!(
                state.turns.is_empty(),
                "Shift+Enter must NOT submit the prompt"
            );
            assert!(
                state.draft.contains('\n'),
                "Shift+Enter must insert a newline into draft, got {:?}",
                state.draft
            );
        }
        _ => panic!("expected QuickAsk content"),
    }

    let mut plain_enter = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    plain_enter.events.push(egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    run_frame(&ctx, &mut app, plain_enter);
    assert!(
        ctx.memory(|m| m.focused()).is_some(),
        "Plain Enter submit must retain input focus"
    );
    match &app.content {
        PopupContent::QuickAsk(state) => {
            assert!(
                state
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("config.json")),
                "Plain Enter should trigger submit_quick_ask (showing missing-key error when unconfigured)"
            );
        }
        _ => panic!("expected QuickAsk content"),
    }
}

#[test]
fn quick_ask_escape_cancels_streaming_first_then_closes_popup() {
    let ctx = egui::Context::default();
    let (mut app, _rt) = test_popup_with_error(&ctx);
    let mut state = QuickAskState::new(None, None);
    state.is_streaming = true;
    state.streaming_text = Some("Partial answer".to_string());
    app.content = PopupContent::QuickAsk(state);
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 260.0));

    let mut esc1 = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    esc1.events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    run_frame(&ctx, &mut app, esc1);
    match &app.content {
        PopupContent::QuickAsk(state) => {
            assert!(!state.is_streaming, "First Escape must abort streaming");
        }
        _ => panic!("Popup should stay open after cancelling an active stream"),
    }

    let mut esc2 = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    esc2.events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    run_frame(&ctx, &mut app, esc2);
    assert!(
        matches!(app.content, PopupContent::Hidden),
        "Second Escape while idle must hide popup"
    );
}

#[test]
fn quick_ask_long_markdown_and_code_wrap_within_popup_width() {
    use crate::providers::AskTurn;

    let ctx = egui::Context::default();
    let (mut app, _rt) = test_popup_with_error(&ctx);
    let mut state = QuickAskState::new(None, None);
    state.turns.push(AskTurn {
        role: AskRole::User,
        text: "explain what test() does with very_long_identifier_name_that_should_wrap_cleanly"
            .to_string(),
        attachment: None,
    });
    state.turns.push(AskTurn {
            role: AskRole::Assistant,
            text: "\
**Summary**: `test()` initializes the worker pool and drains pending jobs.\n\
\n\
- Uses `Arc<Mutex<Vec<String>>>` to share state across spawned Tokio tasks without data races.\n\
- Logs completion timing for `C:\\Users\\PC\\Desktop\\very-long-workspace-folder\\reticle.exe`.\n\
\n\
```rust\n\
pub fn test_very_long_function_signature_for_wrapping(input: &str) -> Result<String, std::io::Error> {\n\
    Ok(input.trim().to_string())\n\
}\n\
```"
                .to_string(),
            attachment: None,
        });
    app.content = PopupContent::QuickAsk(state);

    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 520.0));
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
        |ui| render_popup(&mut app, ui, &ctx.clone()),
    );
    out.textures_delta.clear();

    let max_shape_right = out
        .shapes
        .iter()
        .map(|s| s.shape.visual_bounding_rect().right())
        .fold(0.0f32, f32::max);
    assert!(
        max_shape_right <= POPUP_WIDTH + 1.0,
        "Quick Ask thread and code blocks must stay within POPUP_WIDTH ({POPUP_WIDTH}px), got max right={max_shape_right:.1}px"
    );
}

#[test]
fn quick_ask_preview_preserves_aspect_ratio_and_bounds_for_wide_normal_and_tall() {
    let wide = fit_preview_size(1200, 120, QUICK_ASK_PREVIEW_MAX_W, QUICK_ASK_PREVIEW_MAX_H);
    assert_eq!(wide, Vec2::new(180.0, 18.0));
    assert!((wide.x / wide.y - 10.0).abs() < 0.01);

    let normal = fit_preview_size(600, 400, QUICK_ASK_PREVIEW_MAX_W, QUICK_ASK_PREVIEW_MAX_H);
    assert_eq!(normal, Vec2::new(96.0, 64.0));
    assert!((normal.x / normal.y - 1.5).abs() < 0.01);

    let tall = fit_preview_size(240, 900, QUICK_ASK_PREVIEW_MAX_W, QUICK_ASK_PREVIEW_MAX_H);
    assert_eq!(tall, Vec2::new(24.0, 64.0));

    for (w, h, expected) in [
        (1200u32, 120u32, wide),
        (600u32, 400u32, normal),
        (240u32, 900u32, tall),
    ] {
        let ctx = egui::Context::default();
        let (mut app, _rt) = test_popup_with_error(&ctx);
        let rgba = vec![90u8; (w as usize) * (h as usize) * 4];
        let preview = build_quick_ask_preview(&ctx, w, h, &rgba);
        let tex_id = preview.texture.id();
        let mut state = QuickAskState::new(
            Some(AskAttachment::Image {
                b64: Arc::new("AAAA".to_string()),
                mime: "image/jpeg",
                label: format!("Snip ({w}×{h})"),
            }),
            None,
        );
        state.pending_preview = Some(preview);
        app.content = PopupContent::QuickAsk(state);

        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(QUICK_ASK_POPUP_WIDTH, 320.0));
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| render_popup(&mut app, ui, &ctx.clone()),
        );
        out.textures_delta.clear();

        let mut preview_rect: Option<Rect> = None;
        let mut max_shape_right = 0.0f32;
        for clipped in &out.shapes {
            let r = clipped.shape.visual_bounding_rect();
            max_shape_right = max_shape_right.max(r.right());
            if let egui::epaint::Shape::Mesh(mesh) = &clipped.shape
                && mesh.texture_id == tex_id
            {
                preview_rect = Some(r);
            }
        }

        let pr = preview_rect.expect("preview texture mesh must be painted");
        assert!(
            pr.width() <= QUICK_ASK_PREVIEW_MAX_W + 0.5
                && pr.height() <= QUICK_ASK_PREVIEW_MAX_H + 0.5,
            "rendered preview ({w}x{h}) exceeded cap 180x64: got {:.1}x{:.1}",
            pr.width(),
            pr.height()
        );
        assert!(
            (pr.width() - (expected.x - 2.0)).abs() <= 1.5
                && (pr.height() - (expected.y - 2.0)).abs() <= 1.5,
            "rendered preview ({w}x{h}) expected ~{:.1}x{:.1}, got {:.1}x{:.1}",
            expected.x - 2.0,
            expected.y - 2.0,
            pr.width(),
            pr.height()
        );
        assert!(
            max_shape_right <= QUICK_ASK_POPUP_WIDTH + 1.0,
            "Quick Ask preview ({w}x{h}) must stay within QUICK_ASK_POPUP_WIDTH ({QUICK_ASK_POPUP_WIDTH}px), got {max_shape_right:.1}px"
        );
    }
}

#[test]
fn quick_ask_preview_remove_button_clears_attachment_and_preview() {
    let ctx = egui::Context::default();
    let (mut app, _rt) = test_popup_with_error(&ctx);
    let rgba = vec![120u8; 600 * 400 * 4];
    let preview = build_quick_ask_preview(&ctx, 600, 400, &rgba);
    let mut state = QuickAskState::new(
        Some(AskAttachment::Image {
            b64: Arc::new("AAAA".to_string()),
            mime: "image/jpeg",
            label: "Snip (600×400)".to_string(),
        }),
        None,
    );
    state.pending_preview = Some(preview);
    app.content = PopupContent::QuickAsk(state);

    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(QUICK_ASK_POPUP_WIDTH, 300.0));
    run_frame(
        &ctx,
        &mut app,
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
    );

    let remove_pos = Pos2::new(
        QUICK_ASK_POPUP_WIDTH - 16.0 - 10.0 - 12.0,
        HEADER_HEIGHT + 8.0 + 32.0,
    );
    let mut down = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    down.events.push(egui::Event::PointerMoved(remove_pos));
    down.events.push(egui::Event::PointerButton {
        pos: remove_pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    run_frame(&ctx, &mut app, down);

    let mut up = egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    up.events.push(egui::Event::PointerMoved(remove_pos));
    up.events.push(egui::Event::PointerButton {
        pos: remove_pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    run_frame(&ctx, &mut app, up);

    match &app.content {
        PopupContent::QuickAsk(state) => {
            assert!(
                state.pending_attachment.is_none(),
                "Clicking × on preview card must clear pending_attachment"
            );
            assert!(
                state.pending_preview.is_none(),
                "Clicking × on preview card must clear pending_preview"
            );
        }
        _ => panic!("expected QuickAsk content"),
    }
}

#[test]
fn quick_ask_initial_composer_is_two_rows_tall_and_fits_width() {
    let ctx = egui::Context::default();
    let (mut app, _rt) = test_popup_with_error(&ctx);
    app.content = PopupContent::QuickAsk(QuickAskState::new(None, None));
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(QUICK_ASK_POPUP_WIDTH, 260.0));

    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
        |ui| render_popup(&mut app, ui, &ctx.clone()),
    );
    out.textures_delta.clear();

    let max_shape_right = out
        .shapes
        .iter()
        .map(|s| s.shape.visual_bounding_rect().right())
        .fold(0.0f32, f32::max);
    assert!(
        max_shape_right <= QUICK_ASK_POPUP_WIDTH + 1.0,
        "Initial Quick Ask composer must stay within QUICK_ASK_POPUP_WIDTH ({QUICK_ASK_POPUP_WIDTH}px), got {max_shape_right:.1}px"
    );

    let composer_rect = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::epaint::Shape::Rect(r)
                if r.fill == theme::BG_CARD && r.rect.top() > HEADER_HEIGHT + 20.0 =>
            {
                Some(r.rect)
            }
            _ => None,
        })
        .max_by(|a, b| a.width().total_cmp(&b.width()))
        .expect("composer frame rect must be painted");

    assert!(
        composer_rect.height() >= 44.0,
        "Initial 2-row Quick Ask composer frame must be >= 44px tall, got {:.1}px",
        composer_rect.height()
    );
}

#[test]
fn quick_ask_multiturn_thread_with_preview_and_composer_stays_within_bounds() {
    use crate::providers::AskTurn;

    let ctx = egui::Context::default();
    let (mut app, _rt) = test_popup_with_error(&ctx);
    let rgba = vec![80u8; 600 * 400 * 4];
    let preview = build_quick_ask_preview(&ctx, 600, 400, &rgba);
    let mut state = QuickAskState::new(
        Some(AskAttachment::Image {
            b64: Arc::new("AAAA".to_string()),
            mime: "image/jpeg",
            label: "Clipboard (600×400)".to_string(),
        }),
        None,
    );
    state.pending_preview = Some(preview);
    for idx in 0..4 {
        state.turns.push(AskTurn {
            role: AskRole::User,
            text: format!("Question #{idx}: inspect this layout and verify wrapping at 460px."),
            attachment: None,
        });
        state.turns.push(AskTurn {
            role: AskRole::Assistant,
            text: format!(
                "**Answer #{idx}**: Multi-turn response with `inline_code` and a bullet list.\n\
                     - Ensures `ScrollArea` clamps the thread height cleanly.\n\
                     - Keeps the preview card and 2-row composer visible without clipping."
            ),
            attachment: None,
        });
    }
    app.content = PopupContent::QuickAsk(state);

    let screen = Rect::from_min_size(
        Pos2::ZERO,
        Vec2::new(QUICK_ASK_POPUP_WIDTH, QUICK_ASK_HEIGHT_MAX),
    );
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
        |ui| render_popup(&mut app, ui, &ctx.clone()),
    );
    out.textures_delta.clear();

    let max_shape_right = out
        .shapes
        .iter()
        .filter_map(|s| {
            let vis = s.shape.visual_bounding_rect().intersect(s.clip_rect);
            vis.is_positive().then_some(vis.right())
        })
        .fold(0.0f32, f32::max);
    let max_shape_bottom = out
        .shapes
        .iter()
        .filter_map(|s| {
            let vis = s.shape.visual_bounding_rect().intersect(s.clip_rect);
            vis.is_positive().then_some(vis.bottom())
        })
        .fold(0.0f32, f32::max);
    let composer_bottom = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::epaint::Shape::Rect(r) if r.fill == theme::BG_CARD => Some(r.rect.bottom()),
            _ => None,
        })
        .fold(0.0f32, f32::max);
    assert!(
        max_shape_right <= QUICK_ASK_POPUP_WIDTH + 1.0,
        "Multi-turn Quick Ask + preview must stay within {QUICK_ASK_POPUP_WIDTH}px width, got {max_shape_right:.1}px"
    );
    assert!(
        max_shape_bottom <= QUICK_ASK_HEIGHT_MAX + 1.0,
        "Multi-turn Quick Ask + preview must stay within {QUICK_ASK_HEIGHT_MAX}px height, got {max_shape_bottom:.1}px"
    );
    assert!(
        composer_bottom <= QUICK_ASK_HEIGHT_MAX,
        "Composer bottom must stay visible inside {QUICK_ASK_HEIGHT_MAX}px, got {composer_bottom:.1}px"
    );
    assert!(
        app.current_height <= QUICK_ASK_HEIGHT_MAX,
        "Synced Quick Ask height must not exceed {QUICK_ASK_HEIGHT_MAX}px, got {:.1}px",
        app.current_height
    );
}

#[test]
fn explain_fallback_renders_local_ocr_below_warning() {
    let ctx = egui::Context::default();
    let (mut app, _rt) = test_popup_with_error(&ctx);
    app.active_action = SnipAction::ExplainCode;
    app.content = PopupContent::Result {
        output: SnipOutput {
            primary_text: String::new(),
            original_text: Some("local fallback text".into()),
            detected_language: None,
            provider_label: "OpenAI".into(),
            warning: Some("Vision model detected no text. Showing local OCR text below.".into()),
            is_markdown: false,
        },
        is_streaming: false,
    };
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 320.0));
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
        |ui| render_popup(&mut app, ui, &ctx.clone()),
    );
    out.textures_delta.clear();
    let has_fallback_text = out.shapes.iter().any(|s| match &s.shape {
        egui::epaint::Shape::Text(t) => t.galley.text().contains("local fallback text"),
        _ => false,
    });
    assert!(
        has_fallback_text,
        "Explain Code fallback must render local OCR text below the warning banner"
    );
}
