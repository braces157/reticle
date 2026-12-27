use super::*;
use crate::config::{AiProviderConfig, AiProviderKind};
use crate::hotkey::{is_bare_print_screen_spec, parse_hotkey};
use crate::snip::toolbar::paint_close_icon;
use egui::{Align, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, Ui, vec2};

const TITLE: &str = "Reticle Settings";
const SIZE: Vec2 = vec2(600., 398.);
const OPENROUTER: &str = "https://openrouter.ai/api/v1";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    General,
    Shortcuts,
    Ai,
    Advanced,
}

pub(super) struct Settings {
    initial: AppConfig,
    draft: AppConfig,
    page: Page,
    listening: Option<usize>,
    error: Option<String>,
    placement: window::WindowPlacement,
    placed: bool,
    focus: bool,
}

enum Action {
    Close,
    Save,
    OpenFile,
}

impl SnipPopupApp {
    pub(super) fn open_settings(&mut self, ctx: &egui::Context) {
        self.reload_config_if_modified();
        let settings = self.settings.get_or_insert_with(|| Settings {
            initial: self.config.clone(),
            draft: self.config.clone(),
            page: Page::General,
            listening: None,
            error: None,
            placement: window::settings_placement(ctx, SIZE),
            placed: false,
            focus: true,
        });
        settings.focus = true;
        ctx.request_repaint();
    }

    pub(crate) fn open_ai_settings(&mut self, ctx: &egui::Context) {
        self.open_settings(ctx);
        if let Some(settings) = &mut self.settings {
            settings.page = Page::Ai;
            settings.listening = None;
        }
    }

    pub(super) fn render_settings(&mut self, ctx: &egui::Context) {
        let Some(settings) = &mut self.settings else {
            return;
        };
        let builder = egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size(settings.placement.size_logical)
            .with_position(settings.placement.pos_logical)
            .with_decorations(false)
            .with_resizable(false);
        let action =
            ctx.show_viewport_immediate(egui::ViewportId::from_hash_of(TITLE), builder, |ui, _| {
                if !settings.placed {
                    window::apply_tool_window_dwm_styling(TITLE);
                    if window::place_window_phys(TITLE, settings.placement.rect_phys, true)
                        .is_some()
                    {
                        settings.placed = true;
                    }
                    window::exclude_window_from_capture(TITLE);
                }
                if settings.focus {
                    window::apply_tool_window_dwm_styling(TITLE);
                    window::exclude_window_from_capture(TITLE);
                    ui.ctx().send_viewport_cmd(ViewportCommand::Focus);
                    settings.focus = false;
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(theme::BG_WINDOW))
                    .show(ui, |ui| settings.draw(ui))
                    .inner
            });
        if action.is_some() {
            settings.listening = None;
        }
        self.tray_controller
            .capture_shortcut(settings.listening.is_some());
        match action {
            Some(Action::Close) => self.settings = None,
            Some(Action::OpenFile) => self.open_config(),
            Some(Action::Save) => {
                match config::try_update_config_file(&self.config_path, &self.config, |latest| {
                    settings.merge(latest)
                }) {
                    Ok((latest, mtime)) => {
                        self.settings = None;
                        self.apply_merged_config(latest, mtime);
                        self.tray_controller.reload_config();
                    }
                    Err(e) => settings.error = Some(e.to_string()),
                }
            }
            None => return,
        }
        ctx.request_repaint();
    }
}

impl Settings {
    fn merge(&self, latest: &mut AppConfig) -> Result<(), String> {
        // A capture, tray action or external edit may have updated other fields since opening.
        macro_rules! apply {
            ($($field:ident).+) => {
                if self.draft.$($field).+ != self.initial.$($field).+ {
                    latest.$($field).+.clone_from(&self.draft.$($field).+);
                }
            };
        }
        apply!(auto_start);
        apply!(override_print_screen);
        apply!(save_dir);
        apply!(record.auto_copy);
        apply!(target_language);
        apply!(hotkey);
        apply!(quick_copy_hotkey);
        apply!(quick_translate_hotkey);
        apply!(quick_ask_hotkey);
        apply!(record_hotkey);
        apply!(speculative_prefetch);
        let old = &self.initial.ai_provider;
        let new = &self.draft.ai_provider;
        let current = &latest.ai_provider;
        if old != new {
            let changed_endpoint = |other: &AiProviderConfig| {
                other.provider != old.provider || other.base_url != old.base_url
            };
            let conflicts = |before: &str, draft: &str, saved: &str| {
                draft != before && saved != before && draft != saved
            };
            if current != old
                && current != new
                && (changed_endpoint(current)
                    || changed_endpoint(new)
                    || conflicts(&old.api_key, &new.api_key, &current.api_key)
                    || conflicts(&old.model, &new.model, &current.model))
            {
                return Err("AI settings changed elsewhere. Reopen Settings and review the provider and key.".into());
            }
            // Switching endpoints must replace the credentials as a unit.
            if changed_endpoint(new) {
                latest.ai_provider = new.clone();
            } else {
                apply!(ai_provider.api_key);
                apply!(ai_provider.model);
            }
        }
        if let (Some(old), Some(new)) = (&self.initial.ssh_tunnel, &self.draft.ssh_tunnel)
            && old.enabled != new.enabled
        {
            if latest.ssh_tunnel.as_ref() != Some(old) && latest.ssh_tunnel.as_ref() != Some(new) {
                return Err("SSH tunnel changed elsewhere. Reopen Settings to review it.".into());
            }
            latest.ssh_tunnel = Some(new.clone());
        }
        Self::validate(latest)
    }

    fn validate(cfg: &AppConfig) -> Result<(), String> {
        let mut seen = Vec::new();
        for (index, spec) in shortcuts(cfg).iter().enumerate() {
            if spec.is_empty() && index != 0 {
                continue;
            }
            let key = parse_hotkey(spec)
                .map_err(|_| format!("Unsupported shortcut for {}.", SHORTCUTS[index]))?;
            if seen.contains(&key.id()) {
                return Err(format!("{} is already used by another shortcut.", spec));
            }
            if index > 1 && cfg.override_print_screen && is_bare_print_screen_spec(spec) {
                return Err("Print Screen is reserved for capture.".into());
            }
            seen.push(key.id());
        }
        if provider_name(&cfg.ai_provider) == "OpenRouter"
            && cfg.ai_provider.has_api_key()
            && cfg.ai_provider.model.trim().is_empty()
        {
            return Err("Enter an OpenRouter model ID.".into());
        }
        Ok(())
    }

    fn draw(&mut self, ui: &mut Ui) -> Option<Action> {
        if ui.input(|i| i.viewport().close_requested()) {
            return Some(Action::Close);
        }
        if !ui.input(|i| i.focused) {
            self.listening = None;
        }
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            if self.listening.take().is_none() && !egui::Popup::is_any_open(ui.ctx()) {
                return Some(Action::Close);
            }
        } else if let Some(index) = self.listening {
            self.listen(ui, index);
        }
        let rect = ui.max_rect();
        let at = |x, y| rect.min + vec2(x, y);
        let width = rect.width();
        let footer = rect.height() - 54.;
        let p = ui.painter().clone();
        let line = Stroke::new(1., theme::BORDER_HAIRLINE);
        p.line_segment([at(0., 44.), at(width, 44.)], line);
        p.line_segment([at(148., 44.), at(148., rect.height())], line);
        let mark = crate::ui::brand::header_mark_texture(ui.ctx());
        egui::Image::new(&mark).paint_at(ui, Rect::from_min_size(at(16., 14.), Vec2::splat(16.)));
        p.text(
            at(40., 22.),
            egui::Align2::LEFT_CENTER,
            "Settings",
            FontId::proportional(13.),
            theme::TEXT_PRIMARY,
        );
        if ui
            .interact(
                Rect::from_min_max(at(0., 0.), at(width - 50., 44.)),
                ui.scope_id().with("drag"),
                Sense::drag(),
            )
            .drag_started()
        {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let close = Rect::from_min_size(at(width - 38., 8.), Vec2::splat(28.));
        let resp = ui.interact(close, ui.scope_id().with("close"), Sense::click());
        if resp.hovered() || resp.has_focus() {
            p.rect_filled(close, 7, theme::BG_PILL_HOVER);
        }
        paint_close_icon(&p, close.center(), theme::TEXT_SECONDARY);
        if resp.on_hover_text("Close (Esc)").clicked() {
            return Some(Action::Close);
        }
        for (i, (page, label)) in [
            (Page::General, "General"),
            (Page::Shortcuts, "Shortcuts"),
            (Page::Ai, "AI and translation"),
            (Page::Advanced, "Advanced"),
        ]
        .into_iter()
        .enumerate()
        {
            let r = Rect::from_min_size(at(8., 56. + 32. * i as f32), vec2(132., 30.));
            let response = ui
                .interact(r, ui.scope_id().with(label), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let active = self.page == page;
            if active || response.hovered() || response.has_focus() {
                p.rect_filled(
                    r,
                    8,
                    Color32::from_white_alpha(if active { 23 } else { 12 }),
                );
            }
            p.text(
                r.left_center() + vec2(10., 0.),
                egui::Align2::LEFT_CENTER,
                label,
                FontId::proportional(13.),
                if active || response.hovered() {
                    theme::TEXT_PRIMARY
                } else {
                    theme::TEXT_TERTIARY
                },
            );
            if response.clicked() {
                self.page = page;
                self.listening = None;
                self.error = None;
            }
        }
        let mut body = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    at(166., 50.),
                    at(width - 18., footer - 1.),
                ))
                .layout(Layout::top_down(Align::Min)),
        );
        let action = egui::ScrollArea::both()
            .id_salt(("settings-body", self.page as u8))
            .auto_shrink([false, false])
            .show(&mut body, |body| {
                body.set_min_width(416.);
                body.set_max_width(416.);
                body.spacing_mut().item_spacing.y = 0.;
                match self.page {
                    Page::General => general(body, &mut self.draft),
                    Page::Shortcuts => self.shortcut_page(body),
                    Page::Ai => ai(body, &mut self.draft, &self.initial.ai_provider),
                    Page::Advanced => {
                        let ssh = self.draft.ssh_tunnel.as_mut().filter(|t| t.is_configured());
                        let note = if ssh.is_some() {
                            "Send requests through your own server."
                        } else {
                            "Set up ssh_tunnel in config.json first."
                        };
                        row(body, "SSH tunnel", note, 60., 40., |ui| {
                            if let Some(tunnel) = ssh {
                                switch(ui, &mut tunnel.enabled);
                            } else {
                                ui.add_enabled_ui(false, |ui| switch(ui, &mut false));
                            }
                        });
                        if row(
                            body,
                            "Settings file",
                            "Edit advanced options in config.json.",
                            60.,
                            134.,
                            |ui| ui.button("Open config.json").clicked(),
                        ) {
                            return Some(Action::OpenFile);
                        }
                    }
                }
                None
            })
            .inner;
        if action.is_some() {
            return action;
        }
        p.line_segment([at(166., footer), at(width - 18., footer)], line);
        if let Some(error) = &self.error {
            ui.put(
                Rect::from_min_max(
                    at(166., footer + 6.),
                    at((width - 194.).max(166.), footer + 48.),
                ),
                egui::Label::new(RichText::new(error).size(12.).color(theme::WARN_TEXT)).truncate(),
            )
            .on_hover_text(error);
        }
        if ui
            .put(
                Rect::from_min_size(at(width - 172., footer + 12.), vec2(72., 30.)),
                egui::Button::new("Cancel").corner_radius(8),
            )
            .clicked()
        {
            return Some(Action::Close);
        }
        if ui
            .put(
                Rect::from_min_size(at(width - 90., footer + 12.), vec2(72., 30.)),
                egui::Button::new(RichText::new("Save").color(theme::CTA_INK))
                    .fill(theme::CTA_FILL)
                    .corner_radius(8),
            )
            .clicked()
        {
            return Some(Action::Save);
        }
        None
    }
}

fn row<T>(
    ui: &mut Ui,
    title: &str,
    note: &str,
    height: f32,
    width: f32,
    control: impl FnOnce(&mut Ui) -> T,
) -> T {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let p = ui.painter();
    if r.top() > ui.max_rect().top() + 1. {
        p.line_segment(
            [r.left_top(), r.right_top()],
            Stroke::new(1., theme::BORDER_HAIRLINE),
        );
    }
    let x = r.right() - width;
    let width = x - 10. - r.left();
    let caption = p.layout(
        title.into(),
        FontId::proportional(13.),
        theme::TEXT_PRIMARY,
        width,
    );
    let description = (!note.is_empty()).then(|| {
        p.layout(
            note.into(),
            FontId::proportional(12.),
            theme::TEXT_MUTED,
            width,
        )
    });
    let h = caption.size().y + description.as_ref().map_or(0., |g| g.size().y + 2.);
    let top = r.left_center() - vec2(0., h * 0.5);
    if let Some(description) = description {
        p.galley(
            top + vec2(0., caption.size().y + 2.),
            description,
            theme::TEXT_MUTED,
        );
    }
    p.galley(top, caption, theme::TEXT_PRIMARY);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(title)
            .max_rect(Rect::from_min_max(
                Pos2::new(x, r.center().y - 15.),
                Pos2::new(r.right(), r.center().y + 15.),
            ))
            .layout(Layout::right_to_left(Align::Center)),
    );
    control(&mut child)
}

fn switch(ui: &mut Ui, value: &mut bool) {
    let (r, resp) = ui.allocate_exact_size(vec2(30., 18.), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        *value = !*value;
    }
    let t = ui.ctx().animate_bool(resp.id, *value);
    let p = ui.painter();
    p.rect_filled(
        r,
        9,
        if *value {
            theme::CTA_FILL
        } else {
            Color32::from_rgb(63, 63, 70)
        },
    );
    if resp.has_focus() || resp.hovered() {
        p.rect_stroke(
            r.expand(2.),
            11,
            Stroke::new(1., theme::BORDER_HIGHLIGHT),
            egui::StrokeKind::Outside,
        );
    }
    p.circle_filled(
        r.left_center() + vec2(9. + 12. * t, 0.),
        7.,
        if *value {
            Color32::from_rgb(24, 24, 27)
        } else {
            Color32::from_rgb(212, 212, 216)
        },
    );
}

fn field(ui: &mut Ui, value: &mut String, hint: &str, password: bool) -> bool {
    ui.add(
        egui::TextEdit::singleline(value)
            .password(password)
            .desired_width(190.)
            .hint_text(hint)
            .margin(egui::Margin::symmetric(9, 6)),
    )
    .changed()
}

fn general(ui: &mut Ui, cfg: &mut AppConfig) {
    row(ui, "Start with Windows", "", 48., 40., |ui| {
        switch(ui, &mut cfg.auto_start)
    });
    let quick = cfg
        .quick_copy_hotkey
        .as_deref()
        .is_some_and(is_bare_print_screen_spec);
    let label =
        if quick || (cfg.quick_copy_hotkey.is_none() && !is_bare_print_screen_spec(&cfg.hotkey)) {
            "Print Screen takes a quick copy"
        } else {
            "Use Print Screen for a new snip"
        };
    row(
        ui,
        label,
        "Override the Windows screenshot shortcut.",
        60.,
        40.,
        |ui| {
            let old = cfg.override_print_screen;
            switch(ui, &mut cfg.override_print_screen);
            if old && !cfg.override_print_screen && quick {
                cfg.quick_copy_hotkey = None;
            } else if !old
                && cfg.override_print_screen
                && cfg.quick_copy_hotkey.is_none()
                && !is_bare_print_screen_spec(&cfg.hotkey)
            {
                cfg.quick_copy_hotkey = Some("PrintScreen".into());
            }
        },
    );
    row(
        ui,
        "Save screenshots to",
        "Leave blank for the default folder.",
        64.,
        210.,
        |ui| {
            let mut path = cfg.save_dir.clone().unwrap_or_default();
            if field(ui, &mut path, r"Pictures\SnipTool", false) {
                cfg.save_dir = (!path.is_empty()).then_some(path);
            }
        },
    );
    row(ui, "Copy recordings when done", "", 48., 40., |ui| {
        switch(ui, &mut cfg.record.auto_copy)
    });
}

const SHORTCUTS: [&str; 5] = [
    "New snip",
    "Quick copy",
    "Quick Ask",
    "Record screen",
    "Quick translate",
];

fn shortcuts(cfg: &AppConfig) -> [&str; 5] {
    [
        &cfg.hotkey,
        cfg.quick_copy_hotkey.as_deref().unwrap_or_default(),
        cfg.quick_ask_hotkey.as_deref().unwrap_or_default(),
        cfg.record_hotkey.as_deref().unwrap_or_default(),
        cfg.quick_translate_hotkey.as_deref().unwrap_or_default(),
    ]
}

impl Settings {
    fn shortcut_page(&mut self, ui: &mut Ui) {
        for (index, title) in SHORTCUTS.iter().enumerate() {
            let listening = self.listening == Some(index);
            let spec = shortcuts(&self.draft)[index];
            let label = if listening {
                "Press keys"
            } else if spec.is_empty() {
                "Off"
            } else if is_bare_print_screen_spec(spec) {
                "PrtSc"
            } else {
                spec
            };
            let border = if listening {
                theme::ACCENT_PICK
            } else {
                theme::BORDER_SUBTLE
            };
            if row(ui, title, "", 48., 182., |ui| {
                ui.add(
                    egui::Button::new(RichText::new(label).monospace().size(12.))
                        .min_size(vec2(108., 28.))
                        .fill(theme::BG_CARD)
                        .corner_radius(8)
                        .stroke(Stroke::new(1., border)),
                )
                .clicked()
            }) {
                self.listening = (!listening).then_some(index);
                self.error = None;
            }
        }
        ui.add_space(8.);
        ui.label(
            RichText::new("Press Esc to cancel or Backspace to clear an optional shortcut.")
                .size(12.)
                .color(theme::TEXT_MUTED),
        );
    }

    fn listen(&mut self, ui: &Ui, index: usize) {
        let Some((key, mods, win)) = ui.input_mut(|i| {
            let (pos, key, mods) =
                i.events
                    .iter()
                    .enumerate()
                    .find_map(|(pos, event)| match event {
                        egui::Event::Key {
                            key,
                            pressed: true,
                            repeat: false,
                            modifiers,
                            ..
                        } if !matches!(
                            key,
                            Key::SuperLeft
                                | Key::SuperRight
                                | Key::ControlLeft
                                | Key::ControlRight
                                | Key::AltLeft
                                | Key::AltRight
                                | Key::ShiftLeft
                                | Key::ShiftRight
                        ) =>
                        {
                            Some((pos, *key, *modifiers))
                        }
                        _ => None,
                    })?;
            // keys_down describes the end of the frame. Undo later Super
            // transitions to recover the modifier at the selected key event.
            let win = [Key::SuperLeft, Key::SuperRight].iter().any(|super_key| {
                i.events[pos + 1..]
                    .iter()
                    .find_map(|event| match event {
                        egui::Event::Key {
                            key,
                            pressed,
                            repeat: false,
                            ..
                        } if key == super_key => Some(!pressed),
                        _ => None,
                    })
                    .unwrap_or_else(|| i.key_down(*super_key))
            });
            i.events.remove(pos);
            Some((key, mods, win))
        }) else {
            return;
        };
        self.assign_shortcut(index, key, mods, win);
    }

    pub(super) fn capture_print_screen(&mut self) {
        if let Some(index) = self.listening {
            self.assign_shortcut(index, Key::PrintScreen, Modifiers::NONE, false);
        }
    }

    fn assign_shortcut(&mut self, index: usize, key: Key, mods: Modifiers, win: bool) {
        let mut spec = String::new();
        if mods.ctrl {
            spec.push_str("Ctrl+");
        }
        if mods.alt {
            spec.push_str("Alt+");
        }
        if mods.shift {
            spec.push_str("Shift+");
        }
        if win {
            spec.push_str("Win+");
        }
        if key == Key::Backspace && spec.is_empty() {
            if index == 0 {
                self.error = Some("New snip needs a shortcut.".into());
                return;
            }
        } else {
            spec.push_str(key.name());
            if parse_hotkey(&spec).is_err() {
                self.error = Some("Choose a letter, number or function key.".into());
                return;
            }
        }
        let cfg = &mut self.draft;
        let optional = (!spec.is_empty()).then(|| spec.clone());
        match index {
            0 => cfg.hotkey = spec,
            1 => cfg.quick_copy_hotkey = optional,
            2 => cfg.quick_ask_hotkey = optional,
            3 => cfg.record_hotkey = optional,
            _ => cfg.quick_translate_hotkey = optional,
        }
        self.listening = None;
        self.error = Self::validate(&self.draft).err();
    }
}

fn provider_name(cfg: &AiProviderConfig) -> &'static str {
    match (
        cfg.provider,
        cfg.base_url.as_deref().map(|url| url.trim_end_matches('/')),
    ) {
        (AiProviderKind::OpenAi, Some(OPENROUTER)) => "OpenRouter",
        (_, Some(url)) if !url.is_empty() => "Custom",
        (AiProviderKind::OpenAi, _) => "OpenAI",
        (AiProviderKind::Gemini, _) => "Gemini",
    }
}

fn select_provider(name: &str, initial: &AiProviderConfig) -> AiProviderConfig {
    if name == provider_name(initial) {
        return initial.clone();
    }
    AiProviderConfig {
        provider: if name == "Gemini" {
            AiProviderKind::Gemini
        } else {
            AiProviderKind::OpenAi
        },
        base_url: (name == "OpenRouter").then(|| OPENROUTER.into()),
        ..Default::default()
    }
}

fn ai(ui: &mut Ui, cfg: &mut AppConfig, initial: &AiProviderConfig) {
    row(ui, "Translate to", "", 46., 194., |ui| {
        if let Some(code) = popup_view::language_picker(ui, &cfg.target_language) {
            cfg.target_language = code.to_string();
        }
    });
    let provider = &mut cfg.ai_provider;
    row(ui, "AI provider", "", 46., 275., |ui| {
        egui::Frame::NONE
            .fill(theme::BG_SEGMENT_TRACK)
            .inner_margin(2)
            .corner_radius(8)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 2.;
                for name in ["Custom", "OpenRouter", "OpenAI", "Gemini"] {
                    if name == "Custom" && provider_name(initial) != "Custom" {
                        continue;
                    }
                    let active = provider_name(provider) == name;
                    let text = RichText::new(name).size(12.).color(if active {
                        theme::TEXT_PRIMARY
                    } else {
                        theme::TEXT_TERTIARY
                    });
                    if ui
                        .add(
                            egui::Button::new(text)
                                .min_size(vec2(0., 24.))
                                .corner_radius(6)
                                .fill(if active {
                                    theme::BG_PILL_ACTIVE
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(Stroke::NONE),
                        )
                        .clicked()
                        && !active
                    {
                        *provider = select_provider(name, initial);
                    }
                }
            });
    });
    let name = provider_name(provider);
    let key_note = if provider_name(initial) != name && initial.has_api_key() {
        "Saving replaces your previous key."
    } else if name == "Custom" {
        "Uses the endpoint in config.json."
    } else {
        "Needed for Ask and Explain."
    };
    row(ui, "API key", key_note, 58., 210., |ui| {
        ui.push_id(name, |ui| {
            field(
                ui,
                &mut provider.api_key,
                &format!("Paste your {name} key"),
                true,
            )
        });
    });
    let hint = if name == "OpenRouter" {
        "provider/model".to_owned()
    } else {
        provider.effective_model().to_owned()
    };
    row(ui, "Model", "", 46., 210., |ui| {
        field(ui, &mut provider.model, &hint, false);
    });
    row(
        ui,
        "Prepare answers early",
        "Free translation may send recognized text before you choose an action.",
        78.,
        40.,
        |ui| switch(ui, &mut cfg.speculative_prefetch),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(page: Page) -> Settings {
        Settings {
            initial: AppConfig::default(),
            draft: AppConfig::default(),
            page,
            listening: None,
            error: None,
            placement: window::WindowPlacement::from_logical(Pos2::ZERO, SIZE, 1.0),
            placed: true,
            focus: false,
        }
    }

    #[test]
    fn edits_preserve_unrelated_changes_and_detect_equivalent_shortcuts() {
        let mut state = settings(Page::Shortcuts);
        assert!(Settings::validate(&state.draft).is_ok());
        state.draft.quick_ask_hotkey = Some("alt + o".into());
        assert!(Settings::validate(&state.draft).is_err());
        state.draft.quick_ask_hotkey = Some("Ctrl+Shift+K".into());
        assert!(Settings::validate(&state.draft).is_ok());
        let mut latest = AppConfig {
            target_language: "th".into(),
            ..AppConfig::default()
        };
        latest.record.fps = 60;
        state.draft.record.auto_copy = !state.initial.record.auto_copy;
        state.merge(&mut latest).unwrap();
        assert_eq!(latest.quick_ask_hotkey.as_deref(), Some("Ctrl+Shift+K"));
        assert_eq!(latest.target_language, "th");
        assert_eq!(latest.record.fps, 60);
        assert_eq!(latest.record.auto_copy, state.draft.record.auto_copy);
    }

    #[test]
    fn settings_rejects_duplicate_on_disk_without_writing() {
        let mut state = settings(Page::Shortcuts);
        state.draft.quick_ask_hotkey = Some("Ctrl+Shift+K".into());
        let mut external = state.initial.clone();
        external.record_hotkey = Some("Shift+Ctrl+K".into());
        let path =
            std::env::temp_dir().join(format!("reticle-conflict-{}.json", std::process::id()));
        external.save_to(&path).unwrap();
        let original = std::fs::read(&path).unwrap();
        let result =
            config::try_update_config_file(&path, &state.initial, |latest| state.merge(latest));
        assert!(matches!(result, Err(config::ConfigError::InvalidChange(_))));
        assert_eq!(std::fs::read(&path).unwrap(), original);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn concurrent_key_rotation_survives_model_edit_but_endpoint_change_conflicts() {
        let mut state = settings(Page::Ai);
        state.initial.ai_provider.api_key = "old".into();
        state.draft = state.initial.clone();
        state.draft.ai_provider.model = "new-model".into();
        let mut latest = state.initial.clone();
        latest.ai_provider.api_key = "rotated".into();
        state.merge(&mut latest).unwrap();
        assert_eq!(latest.ai_provider.api_key, "rotated");
        assert_eq!(latest.ai_provider.model, "new-model");
        latest.ai_provider.base_url = Some("https://example.org/v1".into());
        assert!(state.merge(&mut latest).is_err());
        assert_eq!(latest.ai_provider.api_key, "rotated");
    }

    #[test]
    fn ssh_toggle_requires_the_reviewed_tunnel() {
        let mut state = settings(Page::Advanced);
        state.initial.ssh_tunnel = Some(config::SshTunnelConfig {
            host: "example.org".into(),
            ..Default::default()
        });
        state.draft = state.initial.clone();
        state.draft.ssh_tunnel.as_mut().unwrap().enabled = true;
        let mut latest = state.initial.clone();
        latest.ssh_tunnel.as_mut().unwrap().port = 2222;
        assert!(state.merge(&mut latest).is_err());
        assert!(!latest.ssh_tunnel.as_ref().unwrap().enabled);
        latest.ssh_tunnel = None;
        assert!(state.merge(&mut latest).is_err());
    }

    #[test]
    fn captures_super_even_when_released_in_same_frame() {
        let ctx = egui::Context::default();
        let mut state = settings(Page::Shortcuts);
        state.listening = Some(0);
        let key = |key, pressed| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let raw = egui::RawInput {
            events: vec![
                key(Key::SuperLeft, true),
                key(Key::F8, true),
                key(Key::SuperLeft, false),
            ],
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| state.listen(ui, 0));
        out.textures_delta.clear();
        assert_eq!(state.draft.hotkey, "Win+F8");
        assert!(state.listening.is_none());
    }

    fn scaled_input(screen: Rect, scale: f32) -> egui::RawInput {
        let mut input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(scale);
        input
    }

    #[test]
    fn small_logical_viewport_keeps_footer_outside_the_scroll_area() {
        let ctx = egui::Context::default();
        theme::apply_theme(&ctx);

        let screen = Rect::from_min_size(Pos2::ZERO, vec2(600., 316.));
        let mut state = settings(Page::Ai);
        let mut out = ctx.run_ui(scaled_input(screen, 2.), |ui| {
            assert_eq!(ui.ctx().pixels_per_point(), 2.);
            state.draw(ui);
        });
        out.textures_delta.clear();
        for label in ["Cancel", "Save"] {
            let (clip, bounds) = out
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::epaint::Shape::Text(t) if t.galley.text() == label => {
                        Some((item.clip_rect, Rect::from_min_size(t.pos, t.galley.size())))
                    }
                    _ => None,
                })
                .unwrap();
            assert!(screen.contains_rect(bounds) && clip.contains_rect(bounds));
            assert!(bounds.top() > screen.bottom() - 54.);
        }
    }

    #[test]
    fn changing_endpoint_does_not_transfer_credentials() {
        let original = AiProviderConfig {
            api_key: "example".into(),
            model: "custom-model".into(),
            base_url: Some("https://example.org/v1".into()),
            ..Default::default()
        };
        for name in ["OpenAI", "OpenRouter", "Gemini"] {
            let selected = select_provider(name, &original);
            assert_eq!(provider_name(&selected), name);
            assert!(!selected.has_api_key());
            assert!(selected.model.is_empty());
        }
        assert_eq!(select_provider("Custom", &original), original);
    }

    #[test]
    fn settings_controls_keep_their_margins_across_scale_factors() {
        for scale in [1., 1.25, 1.5, 2.] {
            let ctx = egui::Context::default();
            theme::apply_theme(&ctx);

            let screen = Rect::from_min_size(Pos2::ZERO, SIZE);
            for page in [Page::General, Page::Ai, Page::Shortcuts, Page::Advanced] {
                let mut state = settings(page);
                let mut out = ctx.run_ui(scaled_input(screen, scale), |ui| {
                    assert_eq!(ui.ctx().pixels_per_point(), scale);
                    assert!(state.draw(ui).is_none());
                });
                out.textures_delta.clear();
                let mut labels = std::collections::HashMap::new();
                for item in &out.shapes {
                    if let egui::epaint::Shape::Text(t) = &item.shape {
                        let bounds = Rect::from_min_size(t.pos, t.galley.size());
                        assert!(
                            screen.expand(1.).contains_rect(bounds),
                            "{} {bounds:?} out of {screen:?} at {scale}",
                            t.galley.text()
                        );
                        labels.insert(t.galley.text(), bounds);
                    }
                }
                assert!((labels["Cancel"].center().y - labels["Save"].center().y).abs() <= 1.);
                if page == Page::Shortcuts {
                    for (label, key) in [
                        ("New snip", "Alt+O"),
                        ("Quick copy", "PrtSc"),
                        ("Quick Ask", "Alt+A"),
                    ] {
                        assert!((labels[label].center().y - labels[key].center().y).abs() <= 1.5);
                        assert!((labels[label].left() - 166.).abs() <= 1.);
                        assert!(labels[label].right() + 20. < labels[key].left());
                    }
                }
            }
        }
    }
}
