use crate::autostart;
use crate::config::{self, AppConfig};
use crate::hotkey::{
    FallbackShortcut, HotkeyRegistration, PrintScreenHook, ShortcutFallbackHook,
    fallback_shortcut_from_spec, is_bare_print_screen_spec, mark_native_shortcut_delivery,
};
use crate::snip::SnipMode;
use crate::ui::brand::build_tray_icon;
use crate::ui::{EguiContextSlot, UiEvent, UiSender};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, PostQuitMessage, PostThreadMessageW, TranslateMessage,
    WM_APP,
};

const WM_SHORTCUT_CAPTURE: u32 = WM_APP + 8;
const WM_RELOAD_CONFIG: u32 = WM_APP + 1;
const WM_SHUTDOWN_TRAY: u32 = WM_APP + 2;
const WM_TOGGLE_AUTOSTART: u32 = WM_APP + 3;
const WM_TOGGLE_SSH_TUNNEL: u32 = WM_APP + 4;
const WM_TOGGLE_PRINT_SCREEN: u32 = WM_APP + 5;
const WM_SET_RECORDING_ACTIVE: u32 = WM_APP + 6;
const WM_SET_RECORDING_IDLE: u32 = WM_APP + 7;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ShortcutSnapshot {
    hotkey: String,
    quick_copy_hotkey: Option<String>,
    quick_translate_hotkey: Option<String>,
    quick_ask_hotkey: Option<String>,
    record_hotkey: Option<String>,
    override_print_screen: bool,
}

impl ShortcutSnapshot {
    fn from_config(cfg: &AppConfig) -> Self {
        Self {
            hotkey: cfg.hotkey.clone(),
            quick_copy_hotkey: cfg.quick_copy_hotkey.clone(),
            quick_translate_hotkey: cfg.quick_translate_hotkey.clone(),
            quick_ask_hotkey: cfg.quick_ask_hotkey.clone(),
            record_hotkey: cfg.record_hotkey.clone(),
            override_print_screen: cfg.override_print_screen,
        }
    }

    fn print_screen_copies(&self) -> bool {
        self.quick_copy_hotkey
            .as_deref()
            .is_some_and(is_bare_print_screen_spec)
    }

    fn print_screen_records(&self) -> bool {
        self.record_hotkey
            .as_deref()
            .is_some_and(is_bare_print_screen_spec)
    }
}

fn primary_uses_print_screen_label(
    hotkey: &str,
    print_screen_active: bool,
    print_screen_copies: bool,
) -> bool {
    let primary_hook = print_screen_active && is_bare_print_screen_spec(hotkey);
    primary_hook || (print_screen_active && !print_screen_copies)
}

#[derive(Default)]
struct HotkeySlots {
    listening: AtomicBool,
    primary: AtomicU32,
    copy: AtomicU32,
    translate: AtomicU32,
    ask: AtomicU32,
    record: AtomicU32,
}

impl HotkeySlots {
    fn event_for_id(&self, id: u32) -> Option<UiEvent> {
        if self.listening.load(Ordering::SeqCst) || id == 0 {
            None
        } else if id == self.primary.load(Ordering::SeqCst) {
            Some(UiEvent::TriggerSnip(SnipMode::Interactive))
        } else if id == self.copy.load(Ordering::SeqCst) {
            Some(UiEvent::TriggerSnip(SnipMode::QuickCopy))
        } else if id == self.translate.load(Ordering::SeqCst) {
            Some(UiEvent::TriggerSnip(SnipMode::QuickTranslate))
        } else if id == self.ask.load(Ordering::SeqCst) {
            Some(UiEvent::TriggerQuickAsk)
        } else if id == self.record.load(Ordering::SeqCst) {
            Some(UiEvent::ToggleRecord)
        } else {
            None
        }
    }

    fn fallback_bindings(
        &self,
        shortcuts: &ShortcutSnapshot,
        print_screen_active: bool,
    ) -> Vec<FallbackShortcut> {
        [
            (
                &self.primary,
                Some(shortcuts.hotkey.as_str()),
                print_screen_active,
            ),
            (
                &self.copy,
                shortcuts.quick_copy_hotkey.as_deref(),
                print_screen_active,
            ),
            (
                &self.translate,
                shortcuts.quick_translate_hotkey.as_deref(),
                false,
            ),
            (&self.ask, shortcuts.quick_ask_hotkey.as_deref(), false),
            (
                &self.record,
                shortcuts.record_hotkey.as_deref(),
                print_screen_active,
            ),
        ]
        .into_iter()
        .filter_map(|(slot, spec, uses_hook)| {
            let id = slot.load(Ordering::SeqCst);
            let spec = spec?;
            if id == 0 || (uses_hook && is_bare_print_screen_spec(spec)) {
                return None;
            }
            fallback_shortcut_from_spec(spec, id)
        })
        .collect()
    }
}

fn format_record_menu_label(spec: Option<&str>, recording: bool, conflict: bool) -> String {
    if recording {
        return match spec {
            Some(hk) if !hk.is_empty() && !conflict => format!("Stop recording ({hk})"),
            _ => "Stop recording".to_string(),
        };
    }
    if conflict {
        return "Record screen (hotkey conflict)".to_string();
    }
    match spec {
        Some(hk) if !hk.is_empty() => format!("Record screen ({hk})"),
        _ => "Record screen".to_string(),
    }
}

fn print_screen_copies(cfg: &AppConfig) -> bool {
    cfg.quick_copy_hotkey
        .as_deref()
        .is_some_and(is_bare_print_screen_spec)
}

fn ssh_enabled(cfg: &AppConfig) -> bool {
    cfg.ssh_tunnel
        .as_ref()
        .is_some_and(|t| t.enabled && t.is_configured())
}

fn shortcut_label(title: &str, spec: Option<&str>) -> String {
    match spec {
        Some(spec) => format!("{title} ({spec})"),
        None => title.to_owned(),
    }
}

fn format_hotkey_label(spec: &str, print_screen_active: bool) -> String {
    if print_screen_active && !is_bare_print_screen_spec(spec) {
        format!("{spec} / PrtSc")
    } else {
        spec.to_string()
    }
}

fn update_tray_hotkey_labels(
    tray_icon: &tray_icon::TrayIcon,
    trigger_menu_item: &MenuItem,
    spec: &str,
    primary_registered: bool,
    print_screen_active: bool,
) {
    if primary_registered {
        let label = format_hotkey_label(spec, print_screen_active);
        trigger_menu_item.set_text(format!("New snip ({label})"));
        let _ = tray_icon.set_tooltip(Some(format!("Reticle ({label})")));
    } else if print_screen_active {
        trigger_menu_item.set_text("New snip (PrtSc)");
        let _ = tray_icon.set_tooltip(Some("Reticle (PrtSc)"));
    } else {
        trigger_menu_item.set_text("New snip (hotkey conflict)");
        let _ = tray_icon.set_tooltip(Some(format!("Reticle — Hotkey conflict: {spec}")));
    }
}

fn post_tray_msg(tid: u32, msg: u32) {
    if tid != 0 {
        // SAFETY: Posts an application-defined WM_APP message to our own tray worker thread.
        unsafe {
            let _ = PostThreadMessageW(tid, msg, Default::default(), Default::default());
        }
    }
}

#[derive(Clone)]
pub struct TrayController {
    slots: Arc<HotkeySlots>,
    thread_id: Arc<AtomicU32>,
}

impl TrayController {
    pub(super) fn capture_shortcut(&self, active: bool) {
        // Gate both callbacks immediately, including events already queued
        // while the tray thread unregisters the native shortcuts.
        if self.slots.listening.swap(active, Ordering::SeqCst) != active {
            post_tray_msg(self.thread_id.load(Ordering::SeqCst), WM_SHORTCUT_CAPTURE);
        }
    }

    pub(super) fn reload_config(&self) {
        post_tray_msg(self.thread_id.load(Ordering::SeqCst), WM_RELOAD_CONFIG);
    }

    pub fn request_shutdown(&self) {
        post_tray_msg(self.thread_id.load(Ordering::SeqCst), WM_SHUTDOWN_TRAY);
    }

    pub fn set_recording(&self, active: bool) {
        let msg = if active {
            WM_SET_RECORDING_ACTIVE
        } else {
            WM_SET_RECORDING_IDLE
        };
        post_tray_msg(self.thread_id.load(Ordering::SeqCst), msg);
    }

    #[cfg(test)]
    pub(crate) fn noop() -> Self {
        Self {
            thread_id: Arc::new(AtomicU32::new(0)),
            slots: Arc::default(),
        }
    }
}

pub fn spawn_tray_and_hotkey_thread(
    initial_config: AppConfig,
    config_path: PathBuf,
    ui_tx: Sender<UiEvent>,
    egui_slot: EguiContextSlot,
) -> TrayController {
    let thread_id = Arc::new(AtomicU32::new(0));
    let tid_writer = Arc::clone(&thread_id);
    let slots = Arc::new(HotkeySlots::default());
    let tray_slots = Arc::clone(&slots);

    std::thread::Builder::new()
        .name("tray-hotkey-loop".to_string())
        .spawn(move || {
            // SAFETY: GetCurrentThreadId has no preconditions.
            let current_tid = unsafe { GetCurrentThreadId() };
            tid_writer.store(current_tid, Ordering::SeqCst);

            let ui = UiSender {
                tx: ui_tx,
                slot: egui_slot,
            };
            if let Some(mut runtime) = TrayRuntime::new(initial_config, config_path, ui, tray_slots)
            {
                runtime.run(current_tid);
            }
        })
        .expect("spawn tray-hotkey-loop thread");

    TrayController { thread_id, slots }
}

struct TrayMenu {
    trigger: MenuItem,
    fast_copy: MenuItem,
    record: MenuItem,
    quick_ask: MenuItem,
    close_pins: MenuItem,
    open_snips: MenuItem,
    open_recs: MenuItem,
    print_screen: CheckMenuItem,
    ssh_tunnel: CheckMenuItem,
    auto_start: CheckMenuItem,
    settings: MenuItem,
    open_cfg: MenuItem,
    reload_cfg: MenuItem,
    quit: MenuItem,
}

impl TrayMenu {
    fn new(cfg: &AppConfig, label: &str) -> Self {
        let copy = if cfg.override_print_screen && print_screen_copies(cfg) {
            Some("PrtSc")
        } else {
            cfg.quick_copy_hotkey.as_deref()
        };
        Self {
            trigger: MenuItem::new(format!("New snip ({label})"), true, None),
            fast_copy: MenuItem::new(shortcut_label("Quick copy", copy), true, None),
            record: MenuItem::new(
                format_record_menu_label(cfg.record_hotkey.as_deref(), false, false),
                true,
                None,
            ),
            quick_ask: MenuItem::new(
                shortcut_label("Quick Ask", cfg.quick_ask_hotkey.as_deref()),
                true,
                None,
            ),
            close_pins: MenuItem::new("Close all pins", true, None),
            open_snips: MenuItem::new("Open Screenshots", true, None),
            open_recs: MenuItem::new("Open Recordings", true, None),
            print_screen: CheckMenuItem::new(
                "Use Print Screen",
                true,
                cfg.override_print_screen,
                None,
            ),
            ssh_tunnel: CheckMenuItem::new("SSH tunnel", true, ssh_enabled(cfg), None),
            auto_start: CheckMenuItem::new(
                "Start with Windows",
                true,
                cfg.auto_start && autostart::is_enabled().unwrap_or(false),
                None,
            ),
            settings: MenuItem::new("Settings", true, None),
            open_cfg: MenuItem::new("Open config.json", true, None),
            reload_cfg: MenuItem::new("Reload config", true, None),
            quit: MenuItem::new("Quit Reticle", true, None),
        }
    }

    fn build(&self) -> Menu {
        let menu = Menu::new();
        let _ = menu.append(&self.trigger);
        let _ = menu.append(&self.fast_copy);
        let _ = menu.append(&self.record);
        let _ = menu.append(&self.quick_ask);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&self.open_snips);
        let _ = menu.append(&self.open_recs);
        let _ = menu.append(&self.close_pins);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&self.settings);
        let _ = menu.append(&self.print_screen);
        let _ = menu.append(&self.ssh_tunnel);
        let _ = menu.append(&self.auto_start);
        let _ = menu.append(&self.open_cfg);
        let _ = menu.append(&self.reload_cfg);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&self.quit);

        menu
    }

    fn listen(&self, current_tid: u32, ui: UiSender, menu_cfg_path: PathBuf) {
        let trigger_id = self.trigger.id().clone();
        let fast_copy_id = self.fast_copy.id().clone();
        let record_id = self.record.id().clone();
        let quick_ask_id = self.quick_ask.id().clone();
        let close_pins_id = self.close_pins.id().clone();
        let open_snips_id = self.open_snips.id().clone();
        let open_recs_id = self.open_recs.id().clone();
        let print_screen_id = self.print_screen.id().clone();
        let ssh_tunnel_id = self.ssh_tunnel.id().clone();
        let auto_start_id = self.auto_start.id().clone();
        let settings_id = self.settings.id().clone();
        let open_cfg_id = self.open_cfg.id().clone();
        let reload_cfg_id = self.reload_cfg.id().clone();
        let quit_id = self.quit.id().clone();

        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let ui_ev = if event.id == trigger_id {
                Some(UiEvent::TriggerSnip(SnipMode::Interactive))
            } else if event.id == fast_copy_id {
                Some(UiEvent::TriggerSnip(SnipMode::QuickCopy))
            } else if event.id == record_id {
                Some(UiEvent::ToggleRecord)
            } else if event.id == quick_ask_id {
                Some(UiEvent::TriggerQuickAsk)
            } else if event.id == close_pins_id {
                Some(UiEvent::CloseAllPins)
            } else if event.id == open_snips_id {
                Some(UiEvent::OpenScreenshotsFolder)
            } else if event.id == open_recs_id {
                Some(UiEvent::OpenRecordingsFolder)
            } else if event.id == settings_id {
                Some(UiEvent::OpenSettings)
            } else if event.id == open_cfg_id {
                Some(UiEvent::OpenConfigRequested(menu_cfg_path.clone()))
            } else if event.id == quit_id {
                Some(UiEvent::Quit)
            } else {
                None
            };
            if let Some(ev) = ui_ev {
                // Quit lets the UI finish async recording finalization before calling
                // `tray_controller.request_shutdown()` (WM_SHUTDOWN_TRAY -> PostQuitMessage).
                ui.send(ev);
            } else if event.id == print_screen_id {
                post_tray_msg(current_tid, WM_TOGGLE_PRINT_SCREEN);
            } else if event.id == ssh_tunnel_id {
                post_tray_msg(current_tid, WM_TOGGLE_SSH_TUNNEL);
            } else if event.id == auto_start_id {
                post_tray_msg(current_tid, WM_TOGGLE_AUTOSTART);
            } else if event.id == reload_cfg_id {
                post_tray_msg(current_tid, WM_RELOAD_CONFIG);
            }
        }));
    }
}

struct TrayRuntime {
    print_screen: Option<PrintScreenHook>,
    registration: Option<HotkeyRegistration>,
    icon: tray_icon::TrayIcon,
    fallback: Option<ShortcutFallbackHook>,
    slots: Arc<HotkeySlots>,
    print_screen_fast_copy: Arc<AtomicBool>,
    recording_active: bool,
    record_hotkey_conflict: bool,
    applied_shortcuts: ShortcutSnapshot,
    menu: TrayMenu,
    cfg: AppConfig,
    path: PathBuf,
    ui: UiSender,
}

impl TrayRuntime {
    fn new(cfg: AppConfig, path: PathBuf, ui: UiSender, slots: Arc<HotkeySlots>) -> Option<Self> {
        let copy = print_screen_copies(&cfg);
        let applied_shortcuts = ShortcutSnapshot::from_config(&cfg);
        let label = format_hotkey_label(
            &cfg.hotkey,
            primary_uses_print_screen_label(&cfg.hotkey, cfg.override_print_screen, copy),
        );
        let menu = TrayMenu::new(&cfg, &label);
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu.build()))
            .with_menu_on_left_click(false)
            .with_tooltip(format!("Reticle ({label})"))
            .with_icon(build_tray_icon())
            .build()
            .map_err(|e| {
                log::error!("Failed to build system tray icon: {e}");
                ui.toast(
                    "Tray Icon Error",
                    format!("Could not create Windows tray icon: {e}"),
                    true,
                );
            })
            .ok()?;
        let registration = HotkeyRegistration::new()
            .map_err(|e| {
                log::warn!("GlobalHotkeyManager init failed: {e}");
                ui.toast(
                    "Hotkey Unavailable",
                    format!("{e}. Use the system tray menu to trigger snips."),
                    true,
                );
            })
            .ok();
        Some(Self {
            print_screen: None,
            fallback: None,
            slots,
            print_screen_fast_copy: Arc::new(AtomicBool::new(copy)),
            recording_active: false,
            record_hotkey_conflict: false,
            applied_shortcuts,
            registration,
            icon,
            menu,
            cfg,
            path,
            ui,
        })
    }

    fn sync_print_screen_hook(&mut self, desired: bool) -> Result<(), crate::hotkey::HotkeyError> {
        if !desired {
            self.print_screen = None;
        } else if self.print_screen.is_none() {
            let ui = self.ui.clone();
            let copy = self.print_screen_fast_copy.clone();
            let slots = self.slots.clone();
            self.print_screen = Some(PrintScreenHook::install(move || {
                if slots.listening.load(Ordering::SeqCst) {
                    ui.send(UiEvent::CapturePrintScreen);
                    return;
                }
                let mode = if copy.load(Ordering::SeqCst) {
                    SnipMode::QuickCopy
                } else {
                    SnipMode::Interactive
                };
                ui.send(UiEvent::TriggerSnip(mode));
            })?);
        }
        Ok(())
    }

    fn configure_shortcuts(&mut self, shortcuts: &ShortcutSnapshot) -> Vec<String> {
        let mut warnings = Vec::new();
        if let Err(err) = self.sync_print_screen_hook(shortcuts.override_print_screen) {
            log::warn!("Failed to install PrintScreen hook: {err}");
            warnings.push(format!("PrintScreen override failed: {err}"));
        }
        self.menu
            .print_screen
            .set_checked(self.print_screen.is_some());
        self.register_hotkeys_from(shortcuts, &mut warnings);
        warnings
    }

    fn register_hotkeys_from(&mut self, shortcuts: &ShortcutSnapshot, warnings: &mut Vec<String>) {
        self.record_hotkey_conflict = false;
        let hooked = self.print_screen.is_some();
        let copy = shortcuts.print_screen_copies();
        self.print_screen_fast_copy.store(copy, Ordering::SeqCst);
        let Some(manager) = &mut self.registration else {
            return;
        };
        manager.clear_all();
        let spec = &shortcuts.hotkey;
        let primary_hook = hooked && is_bare_print_screen_spec(spec);
        let id = if primary_hook {
            manager.clear_primary();
            0
        } else {
            match manager.register_from_str(spec) {
                Ok(hk) => hk.id(),
                Err(err) => {
                    log::warn!("Hotkey conflict for '{spec}': {err}");
                    warnings.push(format!(
                        "{err}.\nOpen config.json from the tray menu to choose another hotkey (e.g. \"Ctrl+Alt+O\")."
                    ));
                    0
                }
            }
        };
        self.slots.primary.store(id, Ordering::SeqCst);
        update_tray_hotkey_labels(
            &self.icon,
            &self.menu.trigger,
            spec,
            id != 0,
            primary_uses_print_screen_label(spec, hooked, copy),
        );

        if hooked && copy {
            manager.clear_quick_copy();
            self.slots.copy.store(0, Ordering::SeqCst);
            self.menu.fast_copy.set_text("Quick copy (PrtSc)");
        } else {
            let spec = shortcuts.quick_copy_hotkey.as_deref();
            record_shortcut(
                &self.slots.copy,
                manager.register_quick_copy_from_str(spec),
                "Fast-copy",
                Some((&self.menu.fast_copy, "Quick copy", spec)),
                warnings,
            );
        }
        record_shortcut(
            &self.slots.translate,
            manager.register_secondary_from_str(shortcuts.quick_translate_hotkey.as_deref()),
            "Quick-translate",
            None,
            warnings,
        );
        let spec = shortcuts.quick_ask_hotkey.as_deref();
        record_shortcut(
            &self.slots.ask,
            manager.register_quick_ask_from_str(spec),
            "Quick-ask",
            Some((&self.menu.quick_ask, "Quick Ask", spec)),
            warnings,
        );
        let record_spec = shortcuts.record_hotkey.as_deref();
        if hooked && shortcuts.print_screen_records() {
            self.slots.record.store(0, Ordering::SeqCst);
            self.record_hotkey_conflict = true;
            self.menu.record.set_text(format_record_menu_label(
                record_spec,
                self.recording_active,
                true,
            ));
            log::warn!("Record hotkey 'PrintScreen' conflicts with active Use Print Screen hook");
            warnings.push(
                "Record hotkey failed: bare PrintScreen is reserved while Use Print Screen is enabled."
                    .to_string(),
            );
        } else {
            match manager.register_record_from_str(record_spec) {
                Ok(Some(hk)) => {
                    self.slots.record.store(hk.id(), Ordering::SeqCst);
                    self.menu.record.set_text(format_record_menu_label(
                        record_spec,
                        self.recording_active,
                        false,
                    ));
                }
                Ok(None) => {
                    self.slots.record.store(0, Ordering::SeqCst);
                    self.menu.record.set_text(format_record_menu_label(
                        None,
                        self.recording_active,
                        false,
                    ));
                }
                Err(err) => {
                    self.slots.record.store(0, Ordering::SeqCst);
                    self.record_hotkey_conflict = true;
                    self.menu.record.set_text(format_record_menu_label(
                        record_spec,
                        self.recording_active,
                        true,
                    ));
                    log::warn!("Record hotkey error: {err}");
                    warnings.push(format!("Record hotkey failed: {err}"));
                }
            }
        }
        if self.recording_active {
            let _ = self.icon.set_tooltip(Some("Reticle — Recording..."));
        }
    }

    fn sync_shortcut_capture(&mut self) {
        if self.slots.listening.load(Ordering::SeqCst) {
            if let Some(manager) = &mut self.registration {
                manager.clear_all();
            }
            if let Some(hook) = &mut self.fallback {
                hook.update(Vec::new());
            }
        } else {
            let mut warnings = Vec::new();
            self.register_hotkeys_from(&self.applied_shortcuts.clone(), &mut warnings);
            self.update_fallback_hook();
            if !warnings.is_empty() {
                self.ui.send(UiEvent::ShowBackgroundToast {
                    title: "Shortcut unavailable".into(),
                    message: warnings.join("\n"),
                    is_warning: true,
                });
            }
        }
    }

    fn update_fallback_hook(&mut self) {
        if let Some(hook) = &mut self.fallback {
            hook.update(
                self.slots
                    .fallback_bindings(&self.applied_shortcuts, self.print_screen.is_some()),
            );
        }
    }

    fn listen(&mut self, tid: u32) {
        // Elevated foreground windows can swallow RegisterHotKey. Both callbacks share IDs for deduplication.
        let bindings = self
            .slots
            .fallback_bindings(&self.applied_shortcuts, self.print_screen.is_some());
        let ui = self.ui.clone();
        let slots = self.slots.clone();
        self.fallback = ShortcutFallbackHook::install(bindings, move |id| {
            if let Some(event) = slots.event_for_id(id) {
                ui.send(event);
            }
        })
        .map_err(|err| log::warn!("Failed to install low-level shortcut fallback hook: {err}"))
        .ok();

        self.menu.listen(tid, self.ui.clone(), self.path.clone());
        let ui = self.ui.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                ui.send(UiEvent::TriggerSnip(SnipMode::Interactive));
            }
        }));
        let ui = self.ui.clone();
        let slots = self.slots.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed
                && mark_native_shortcut_delivery(event.id)
                && let Some(event) = slots.event_for_id(event.id)
            {
                ui.send(event);
            }
        }));
    }

    fn latest_config(&self) -> AppConfig {
        config::load_or_create_at(&self.path).unwrap_or_else(|_| self.cfg.clone())
    }

    fn persist_toggle(
        &mut self,
        title: &str,
        success: impl Into<String>,
        warning: &str,
        fallback_base: AppConfig,
        mutate: impl Fn(&mut AppConfig),
    ) {
        let (updated, save_err) = match config::update_config_file(&self.path, &self.cfg, &mutate) {
            Ok(cfg) => (cfg, None),
            Err(err) => {
                let mut fallback = fallback_base;
                mutate(&mut fallback);
                (fallback, Some(err))
            }
        };
        self.cfg = updated;
        let _ = self.ui.tx.send(UiEvent::ConfigUpdated {
            config: Box::new(self.cfg.clone()),
            toast: None,
        });
        match save_err {
            None => self.ui.toast(title, success, false),
            Some(err) => self.ui.toast(
                title,
                format!("{warning}, but could not save config.json: {err}"),
                true,
            ),
        }
    }

    fn handle_toggle_print_screen(&mut self) {
        let desired = self.menu.print_screen.is_checked();
        if let Err(err) = self.sync_print_screen_hook(desired) {
            log::warn!("Failed to toggle PrintScreen override to {desired}: {err}");
            self.menu.print_screen.set_checked(!desired);
            self.ui.toast(
                "PrintScreen Key",
                format!("Could not install PrintScreen keyboard hook: {err}"),
                true,
            );
            return;
        }
        let fallback_base = self.cfg.clone();
        let (updated, save_err) = match config::update_config_file(&self.path, &self.cfg, |cfg| {
            cfg.override_print_screen = desired;
        }) {
            Ok(cfg) => (cfg, None),
            Err(err) => {
                let mut fallback = fallback_base;
                fallback.override_print_screen = desired;
                (fallback, Some(err))
            }
        };
        self.cfg = updated;
        // Keep the working applied shortcut chords intact across PrintScreen toggles even if
        // config.json currently holds an unapplied/invalid hotkey after an earlier rollback.
        self.applied_shortcuts.override_print_screen = desired;
        let shortcuts = self.applied_shortcuts.clone();
        let copy = shortcuts.print_screen_copies();
        let prtsc_for_record = shortcuts.print_screen_records();
        if is_bare_print_screen_spec(&shortcuts.hotkey) || copy || prtsc_for_record {
            self.register_hotkeys_from(&shortcuts, &mut Vec::new());
        } else {
            update_tray_hotkey_labels(
                &self.icon,
                &self.menu.trigger,
                &shortcuts.hotkey,
                self.slots.primary.load(Ordering::SeqCst) != 0,
                primary_uses_print_screen_label(
                    &shortcuts.hotkey,
                    self.print_screen.is_some(),
                    copy,
                ),
            );
            if self.recording_active {
                let _ = self.icon.set_tooltip(Some("Reticle — Recording..."));
            }
        }
        self.update_fallback_hook();
        let _ = self.ui.tx.send(UiEvent::ConfigUpdated {
            config: Box::new(self.cfg.clone()),
            toast: None,
        });
        let message = if desired && copy {
            "Enabled — PrintScreen now triggers Quick copy."
        } else if desired {
            "Enabled — PrintScreen now triggers Reticle."
        } else {
            "Disabled — restored default Windows PrintScreen behavior."
        };
        match save_err {
            None => self.ui.toast("PrintScreen Key", message, false),
            Some(err) => self.ui.toast(
                "PrintScreen Key",
                format!("Updated PrintScreen override, but could not save config.json: {err}"),
                true,
            ),
        }
    }

    fn handle_toggle_ssh_tunnel(&mut self) {
        let desired = self.menu.ssh_tunnel.is_checked();
        let precheck = self.latest_config();
        let Some((host, local_port)) = precheck
            .ssh_tunnel
            .as_ref()
            .filter(|t| t.is_configured())
            .map(|t| (t.host.clone(), t.local_port))
        else {
            self.menu.ssh_tunnel.set_checked(false);
            self.ui.toast("SSH tunnel", "Add an \"ssh_tunnel\" entry in config.json first (Open config.json from the tray menu).", true);
            return;
        };
        let message = if desired {
            format!("On — routing Reticle via {host} (127.0.0.1:{local_port}).")
        } else {
            "Off — hidden SSH tunnel stopped; using direct connection.".to_string()
        };
        self.persist_toggle("SSH tunnel", message, "Toggled tunnel", precheck, |cfg| {
            if let Some(t) = cfg.ssh_tunnel.as_mut() {
                t.enabled = desired;
            }
        });
    }

    fn handle_toggle_autostart(&mut self) {
        let desired = self.menu.auto_start.is_checked();
        if let Err(err) = autostart::set_enabled(desired) {
            log::warn!("Failed to toggle auto-start to {desired}: {err}");
            self.menu.auto_start.set_checked(!desired);
            self.ui.toast(
                "Start with Windows",
                format!("Could not update Windows startup entry: {err}"),
                true,
            );
            return;
        }
        let message = if desired {
            "Enabled — Reticle will launch quietly in the tray when you sign in."
        } else {
            "Disabled — Reticle will no longer start automatically at sign-in."
        };
        let fallback_base = self.cfg.clone();
        self.persist_toggle(
            "Start with Windows",
            message,
            "Updated Windows startup",
            fallback_base,
            |cfg| cfg.auto_start = desired,
        );
    }

    fn handle_reload_config(&mut self) {
        let new_cfg = match config::load_or_create_at(&self.path) {
            Ok(cfg) => cfg,
            Err(err) => {
                log::warn!("Failed to reload config: {err}");
                self.ui.toast(
                    "Config Error",
                    format!("Could not parse config.json: {err}"),
                    true,
                );
                return;
            }
        };
        let prev_shortcuts = self.applied_shortcuts.clone();
        let prev_prtsc_active = self.print_screen.is_some();
        let next_shortcuts = ShortcutSnapshot::from_config(&new_cfg);
        self.cfg = new_cfg.clone();
        let mut warnings = self.configure_shortcuts(&next_shortcuts);
        // If reload failed to register any primary shortcut while the previous config had a
        // working set, roll back hotkeys so the user isn't left stranded without working shortcuts.
        if !warnings.is_empty()
            && self.slots.primary.load(Ordering::SeqCst) == 0
            && !(self.print_screen.is_some() && is_bare_print_screen_spec(&next_shortcuts.hotkey))
        {
            let _ = self.sync_print_screen_hook(prev_prtsc_active);
            self.menu
                .print_screen
                .set_checked(self.print_screen.is_some());
            self.register_hotkeys_from(&prev_shortcuts, &mut Vec::new());
            warnings
                .push("Kept previous working shortcuts until conflict is resolved.".to_string());
        } else {
            self.applied_shortcuts = next_shortcuts;
        }
        self.update_fallback_hook();
        match autostart::sync(new_cfg.auto_start) {
            Ok(()) => self.menu.auto_start.set_checked(new_cfg.auto_start),
            Err(err) => {
                self.menu
                    .auto_start
                    .set_checked(autostart::is_enabled().unwrap_or(false));
                warnings.push(format!("Auto-start sync failed: {err}"));
            }
        }
        self.menu.ssh_tunnel.set_checked(ssh_enabled(&new_cfg));
        let message = if warnings.is_empty() {
            "Settings reloaded".to_string()
        } else {
            warnings.join("\n")
        };
        self.ui.send(UiEvent::ConfigUpdated {
            config: Box::new(new_cfg),
            toast: Some(message),
        });
    }

    fn handle_recording_state(&mut self, active: bool) {
        self.recording_active = active;
        self.menu.record.set_text(format_record_menu_label(
            self.applied_shortcuts.record_hotkey.as_deref(),
            self.recording_active,
            self.record_hotkey_conflict,
        ));
        if self.recording_active {
            let _ = self.icon.set_tooltip(Some("Reticle — Recording..."));
        } else {
            let hooked = self.print_screen.is_some();
            let copy = self.applied_shortcuts.print_screen_copies();
            update_tray_hotkey_labels(
                &self.icon,
                &self.menu.trigger,
                &self.applied_shortcuts.hotkey,
                self.slots.primary.load(Ordering::SeqCst) != 0,
                primary_uses_print_screen_label(&self.applied_shortcuts.hotkey, hooked, copy),
            );
        }
    }

    fn run(&mut self, tid: u32) {
        let initial_shortcuts = self.applied_shortcuts.clone();
        let warnings = self.configure_shortcuts(&initial_shortcuts);
        if !warnings.is_empty() {
            self.ui.toast("Hotkey Conflict", warnings.join("\n"), true);
        }
        self.listen(tid);
        let mut msg = MSG::default();
        // SAFETY: The tray and hotkey windows belong to this thread.
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                match msg.message {
                    WM_SHORTCUT_CAPTURE => self.sync_shortcut_capture(),
                    WM_TOGGLE_PRINT_SCREEN => self.handle_toggle_print_screen(),
                    WM_TOGGLE_SSH_TUNNEL => self.handle_toggle_ssh_tunnel(),
                    WM_TOGGLE_AUTOSTART => self.handle_toggle_autostart(),
                    WM_RELOAD_CONFIG => self.handle_reload_config(),
                    WM_SET_RECORDING_ACTIVE => self.handle_recording_state(true),
                    WM_SET_RECORDING_IDLE => self.handle_recording_state(false),
                    WM_SHUTDOWN_TRAY => PostQuitMessage(0),
                    _ => {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
        }
        TrayIconEvent::set_event_handler::<fn(TrayIconEvent)>(None);
        MenuEvent::set_event_handler::<fn(MenuEvent)>(None);
        GlobalHotKeyEvent::set_event_handler::<fn(GlobalHotKeyEvent)>(None);
    }
}

fn record_shortcut(
    slot: &AtomicU32,
    result: Result<Option<global_hotkey::hotkey::HotKey>, crate::hotkey::HotkeyError>,
    name: &str,
    item: Option<(&MenuItem, &str, Option<&str>)>,
    warnings: &mut Vec<String>,
) {
    let (id, conflict) = match result {
        Ok(Some(hk)) => (hk.id(), false),
        Ok(None) => (0, false),
        Err(err) => {
            log::warn!("{name} hotkey error: {err}");
            warnings.push(format!("{name} hotkey failed: {err}"));
            (0, true)
        }
    };
    slot.store(id, Ordering::SeqCst);
    if let Some((menu, title, spec)) = item {
        let label = if conflict {
            Some("hotkey conflict")
        } else if id == 0 {
            None
        } else {
            spec
        };
        menu.set_text(shortcut_label(title, label));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots() -> HotkeySlots {
        HotkeySlots {
            listening: AtomicBool::new(false),
            primary: AtomicU32::new(1),
            copy: AtomicU32::new(2),
            translate: AtomicU32::new(3),
            ask: AtomicU32::new(4),
            record: AtomicU32::new(5),
        }
    }

    #[test]
    fn shortcut_capture_blocks_both_dispatch_paths_until_restored() {
        let tray = TrayController {
            thread_id: Arc::default(),
            slots: Arc::new(slots()),
        };
        tray.capture_shortcut(true);
        for id in 1..=5 {
            assert!(tray.slots.event_for_id(id).is_none());
        }
        tray.capture_shortcut(false);
        for id in 1..=5 {
            assert!(tray.slots.event_for_id(id).is_some());
        }
    }

    #[test]
    fn routes_registered_ids_and_ignores_disabled_and_stale_ids() {
        let slots = slots();
        assert!(matches!(
            slots.event_for_id(1),
            Some(UiEvent::TriggerSnip(SnipMode::Interactive))
        ));
        assert!(matches!(
            slots.event_for_id(2),
            Some(UiEvent::TriggerSnip(SnipMode::QuickCopy))
        ));
        assert!(matches!(
            slots.event_for_id(3),
            Some(UiEvent::TriggerSnip(SnipMode::QuickTranslate))
        ));
        assert!(matches!(
            slots.event_for_id(4),
            Some(UiEvent::TriggerQuickAsk)
        ));
        assert!(matches!(slots.event_for_id(5), Some(UiEvent::ToggleRecord)));
        slots.copy.store(0, Ordering::SeqCst);
        assert!(slots.event_for_id(0).is_none());
        assert!(slots.event_for_id(2).is_none());
        assert!(slots.event_for_id(99).is_none());
    }

    #[test]
    fn fallback_skips_disabled_missing_invalid_and_hook_owned_chords() {
        let slots = slots();
        let mut cfg = AppConfig {
            hotkey: "PrintScreen".into(),
            quick_copy_hotkey: Some("PrtSc".into()),
            quick_translate_hotkey: Some("Ctrl+T".into()),
            quick_ask_hotkey: Some("Alt+A".into()),
            record_hotkey: Some("Alt+Shift+R".into()),
            ..Default::default()
        };
        let ids = |cfg: &AppConfig, active| {
            let shortcuts = ShortcutSnapshot::from_config(cfg);
            slots
                .fallback_bindings(&shortcuts, active)
                .into_iter()
                .map(|b| b.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&cfg, false), [1, 2, 3, 4, 5]);
        assert_eq!(ids(&cfg, true), [3, 4, 5]);
        cfg.hotkey = "Ctrl+PrintScreen".into();
        cfg.quick_copy_hotkey = None;
        cfg.quick_translate_hotkey = Some("Invalid".into());
        cfg.record_hotkey = Some("PrintScreen".into());
        slots.ask.store(0, Ordering::SeqCst);
        assert_eq!(ids(&cfg, true), [1]);
    }

    #[test]
    fn hotkey_label_appends_prtsc_only_when_needed() {
        assert_eq!(format_hotkey_label("Ctrl+Shift+O", false), "Ctrl+Shift+O");
        assert_eq!(
            format_hotkey_label("Ctrl+Shift+O", true),
            "Ctrl+Shift+O / PrtSc"
        );
        assert_eq!(format_hotkey_label("PrintScreen", true), "PrintScreen");
        assert_eq!(format_hotkey_label("PrtSc", true), "PrtSc");
        assert!(primary_uses_print_screen_label("PrintScreen", true, true));
        assert!(primary_uses_print_screen_label("Alt+O", true, false));
        assert!(!primary_uses_print_screen_label("Alt+O", true, true));
        assert!(!primary_uses_print_screen_label("PrintScreen", false, true));
    }
}
