use crate::autostart;
use crate::config::{self, AppConfig};
use crate::hotkey::{
    FallbackShortcut, HotkeyRegistration, PrintScreenHook, ShortcutFallbackHook,
    fallback_shortcut_from_spec, is_bare_print_screen_spec, mark_native_shortcut_delivery,
};
use crate::snip::SnipMode;
use crate::ui::brand::build_tray_icon;
use crate::ui::{EguiContextSlot, UiEvent, wake_ui};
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

const WM_RELOAD_CONFIG: u32 = WM_APP + 1;
const WM_SHUTDOWN_TRAY: u32 = WM_APP + 2;
const WM_TOGGLE_AUTOSTART: u32 = WM_APP + 3;
const WM_TOGGLE_SSH_TUNNEL: u32 = WM_APP + 4;
const WM_TOGGLE_PRINT_SCREEN: u32 = WM_APP + 5;

#[derive(Default)]
struct HotkeySlots {
    primary: AtomicU32,
    copy: AtomicU32,
    translate: AtomicU32,
    ask: AtomicU32,
}

impl HotkeySlots {
    fn event_for_id(&self, id: u32) -> Option<UiEvent> {
        if id == 0 {
            None
        } else if id == self.primary.load(Ordering::SeqCst) {
            Some(UiEvent::TriggerSnip(SnipMode::Interactive))
        } else if id == self.copy.load(Ordering::SeqCst) {
            Some(UiEvent::TriggerSnip(SnipMode::QuickCopy))
        } else if id == self.translate.load(Ordering::SeqCst) {
            Some(UiEvent::TriggerSnip(SnipMode::QuickTranslate))
        } else if id == self.ask.load(Ordering::SeqCst) {
            Some(UiEvent::TriggerQuickAsk)
        } else {
            None
        }
    }

    fn fallback_bindings(
        &self,
        cfg: &AppConfig,
        print_screen_active: bool,
    ) -> Vec<FallbackShortcut> {
        [
            (
                &self.primary,
                Some(cfg.hotkey.as_str()),
                print_screen_active,
            ),
            (
                &self.copy,
                cfg.quick_copy_hotkey.as_deref(),
                print_screen_active,
            ),
            (
                &self.translate,
                cfg.quick_translate_hotkey.as_deref(),
                false,
            ),
            (&self.ask, cfg.quick_ask_hotkey.as_deref(), false),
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
        trigger_menu_item.set_text(format!("New Snip ({label})"));
        let _ = tray_icon.set_tooltip(Some(format!("Reticle ({label})")));
    } else if print_screen_active {
        trigger_menu_item.set_text("New Snip (PrtSc)");
        let _ = tray_icon.set_tooltip(Some("Reticle (PrtSc)"));
    } else {
        trigger_menu_item.set_text("New Snip (hotkey conflict)");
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
struct UiSender {
    tx: Sender<UiEvent>,
    slot: EguiContextSlot,
}

impl UiSender {
    fn send(&self, event: UiEvent) {
        let _ = self.tx.send(event);
        wake_ui(&self.slot);
    }

    fn toast(&self, title: &str, message: impl Into<String>, is_warning: bool) {
        self.send(UiEvent::ShowToast {
            title: title.into(),
            message: message.into(),
            is_warning,
        });
    }
}

#[derive(Clone)]
pub struct TrayController {
    thread_id: Arc<AtomicU32>,
}

impl TrayController {
    pub fn request_shutdown(&self) {
        post_tray_msg(self.thread_id.load(Ordering::SeqCst), WM_SHUTDOWN_TRAY);
    }

    #[cfg(test)]
    pub(crate) fn noop() -> Self {
        Self {
            thread_id: Arc::new(AtomicU32::new(0)),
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
            if let Some(mut runtime) = TrayRuntime::new(initial_config, config_path, ui) {
                runtime.run(current_tid);
            }
        })
        .expect("spawn tray-hotkey-loop thread");

    TrayController { thread_id }
}

struct TrayMenu {
    trigger: MenuItem,
    fast_copy: MenuItem,
    quick_ask: MenuItem,
    close_pins: MenuItem,
    open_snips: MenuItem,
    print_screen: CheckMenuItem,
    ssh_tunnel: CheckMenuItem,
    auto_start: CheckMenuItem,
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
            trigger: MenuItem::new(format!("New Snip ({label})"), true, None),
            fast_copy: MenuItem::new(shortcut_label("Fast Copy Snip", copy), true, None),
            quick_ask: MenuItem::new(
                shortcut_label("Quick AI Ask", cfg.quick_ask_hotkey.as_deref()),
                true,
                None,
            ),
            close_pins: MenuItem::new("Close All Pinned Screenshots", true, None),
            open_snips: MenuItem::new("Open Screenshots Folder", true, None),
            print_screen: CheckMenuItem::new(
                "Use PrintScreen Key",
                true,
                cfg.override_print_screen,
                None,
            ),
            ssh_tunnel: CheckMenuItem::new("SSH Proxy Tunnel", true, ssh_enabled(cfg), None),
            auto_start: CheckMenuItem::new(
                "Start with Windows",
                true,
                cfg.auto_start && autostart::is_enabled().unwrap_or(false),
                None,
            ),
            open_cfg: MenuItem::new("Open config.json", true, None),
            reload_cfg: MenuItem::new("Reload config", true, None),
            quit: MenuItem::new("Quit", true, None),
        }
    }

    fn build(&self) -> Menu {
        let menu = Menu::new();
        let _ = menu.append(&self.trigger);
        let _ = menu.append(&self.fast_copy);
        let _ = menu.append(&self.quick_ask);
        let _ = menu.append(&self.close_pins);
        let _ = menu.append(&self.open_snips);
        let _ = menu.append(&PredefinedMenuItem::separator());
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
        let quick_ask_id = self.quick_ask.id().clone();
        let close_pins_id = self.close_pins.id().clone();
        let open_snips_id = self.open_snips.id().clone();
        let print_screen_id = self.print_screen.id().clone();
        let ssh_tunnel_id = self.ssh_tunnel.id().clone();
        let auto_start_id = self.auto_start.id().clone();
        let open_cfg_id = self.open_cfg.id().clone();
        let reload_cfg_id = self.reload_cfg.id().clone();
        let quit_id = self.quit.id().clone();

        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let ui_ev = if event.id == trigger_id {
                Some(UiEvent::TriggerSnip(SnipMode::Interactive))
            } else if event.id == fast_copy_id {
                Some(UiEvent::TriggerSnip(SnipMode::QuickCopy))
            } else if event.id == quick_ask_id {
                Some(UiEvent::TriggerQuickAsk)
            } else if event.id == close_pins_id {
                Some(UiEvent::CloseAllPins)
            } else if event.id == open_snips_id {
                Some(UiEvent::OpenScreenshotsFolder)
            } else if event.id == open_cfg_id {
                Some(UiEvent::OpenConfigRequested(menu_cfg_path.clone()))
            } else if event.id == quit_id {
                Some(UiEvent::Quit)
            } else {
                None
            };
            if let Some(ev) = ui_ev {
                let is_quit = matches!(ev, UiEvent::Quit);
                ui.send(ev);
                if is_quit {
                    // SAFETY: Ends the tray Win32 message loop.
                    unsafe { PostQuitMessage(0) };
                }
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
    menu: TrayMenu,
    cfg: AppConfig,
    path: PathBuf,
    ui: UiSender,
}

impl TrayRuntime {
    fn new(cfg: AppConfig, path: PathBuf, ui: UiSender) -> Option<Self> {
        let copy = print_screen_copies(&cfg);
        let label = format_hotkey_label(&cfg.hotkey, cfg.override_print_screen && !copy);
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
            slots: Arc::default(),
            print_screen_fast_copy: Arc::new(AtomicBool::new(copy)),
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
            self.print_screen = Some(PrintScreenHook::install(move || {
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

    fn configure_shortcuts(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();
        if let Err(err) = self.sync_print_screen_hook(self.cfg.override_print_screen) {
            log::warn!("Failed to install PrintScreen hook: {err}");
            warnings.push(format!("PrintScreen override failed: {err}"));
        }
        self.menu
            .print_screen
            .set_checked(self.print_screen.is_some());
        self.register_hotkeys(&mut warnings);
        warnings
    }

    fn register_hotkeys(&mut self, warnings: &mut Vec<String>) {
        let hooked = self.print_screen.is_some();
        let copy = print_screen_copies(&self.cfg);
        self.print_screen_fast_copy.store(copy, Ordering::SeqCst);
        let Some(manager) = &mut self.registration else {
            return;
        };
        let spec = &self.cfg.hotkey;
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
            primary_hook || (hooked && !copy),
        );

        let cfg = &self.cfg;
        if hooked && copy {
            manager.clear_quick_copy();
            self.slots.copy.store(0, Ordering::SeqCst);
            self.menu.fast_copy.set_text("Fast Copy Snip (PrtSc)");
        } else {
            let spec = cfg.quick_copy_hotkey.as_deref();
            record_shortcut(
                &self.slots.copy,
                manager.register_quick_copy_from_str(spec),
                "Fast-copy",
                Some((&self.menu.fast_copy, "Fast Copy Snip", spec)),
                warnings,
            );
        }
        record_shortcut(
            &self.slots.translate,
            manager.register_secondary_from_str(cfg.quick_translate_hotkey.as_deref()),
            "Quick-translate",
            None,
            warnings,
        );
        let spec = cfg.quick_ask_hotkey.as_deref();
        record_shortcut(
            &self.slots.ask,
            manager.register_quick_ask_from_str(spec),
            "Quick-ask",
            Some((&self.menu.quick_ask, "Quick AI Ask", spec)),
            warnings,
        );
    }

    fn update_fallback_hook(&mut self) {
        if let Some(hook) = &mut self.fallback {
            hook.update(
                self.slots
                    .fallback_bindings(&self.cfg, self.print_screen.is_some()),
            );
        }
    }

    fn listen(&mut self, tid: u32) {
        // Elevated foreground windows can swallow RegisterHotKey. Both callbacks share IDs for deduplication.
        let bindings = self
            .slots
            .fallback_bindings(&self.cfg, self.print_screen.is_some());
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

    fn save_toggle(&self, title: &str, success: impl Into<String>, warning: &str) {
        let result = self.cfg.save_to(&self.path);
        let _ = self.ui.tx.send(UiEvent::ConfigUpdated {
            config: self.cfg.clone(),
            toast: None,
        });
        match result {
            Ok(()) => self.ui.toast(title, success, false),
            Err(err) => self.ui.toast(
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
        self.cfg = self.latest_config();
        self.cfg.override_print_screen = desired;
        let copy = print_screen_copies(&self.cfg);
        if is_bare_print_screen_spec(&self.cfg.hotkey) || copy {
            self.register_hotkeys(&mut Vec::new());
        } else {
            update_tray_hotkey_labels(
                &self.icon,
                &self.menu.trigger,
                &self.cfg.hotkey,
                self.slots.primary.load(Ordering::SeqCst) != 0,
                desired,
            );
        }
        self.update_fallback_hook();
        let message = if desired && copy {
            "Enabled — PrintScreen now triggers Fast Copy Snip."
        } else if desired {
            "Enabled — PrintScreen now triggers Reticle."
        } else {
            "Disabled — restored default Windows PrintScreen behavior."
        };
        self.save_toggle("PrintScreen Key", message, "Updated PrintScreen override");
    }

    fn handle_toggle_ssh_tunnel(&mut self) {
        let desired = self.menu.ssh_tunnel.is_checked();
        let mut updated = self.latest_config();
        let Some(tunnel) = updated.ssh_tunnel.as_mut().filter(|t| t.is_configured()) else {
            self.menu.ssh_tunnel.set_checked(false);
            self.ui.toast("SSH Proxy Tunnel", "Add an \"ssh_tunnel\" entry in config.json first (Open config.json from the tray menu).", true);
            return;
        };
        tunnel.enabled = desired;
        let message = if desired {
            format!(
                "On — routing Reticle via {} (127.0.0.1:{}).",
                tunnel.host, tunnel.local_port
            )
        } else {
            "Off — hidden SSH tunnel stopped; using direct connection.".to_string()
        };
        self.cfg = updated;
        self.save_toggle("SSH Proxy Tunnel", message, "Toggled tunnel");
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
        self.cfg = self.latest_config();
        self.cfg.auto_start = desired;
        let message = if desired {
            "Enabled — Reticle will launch quietly in the tray when you sign in."
        } else {
            "Disabled — Reticle will no longer start automatically at sign-in."
        };
        self.save_toggle("Start with Windows", message, "Updated Windows startup");
    }

    fn handle_reload_config(&mut self) {
        self.cfg = match config::load_or_create_at(&self.path) {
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
        let mut warnings = self.configure_shortcuts();
        self.update_fallback_hook();
        match autostart::sync(self.cfg.auto_start) {
            Ok(()) => self.menu.auto_start.set_checked(self.cfg.auto_start),
            Err(err) => {
                self.menu
                    .auto_start
                    .set_checked(autostart::is_enabled().unwrap_or(false));
                warnings.push(format!("Auto-start sync failed: {err}"));
            }
        }
        self.menu.ssh_tunnel.set_checked(ssh_enabled(&self.cfg));
        let message = if warnings.is_empty() {
            "Configuration reloaded successfully.".to_string()
        } else {
            warnings.join("\n")
        };
        self.ui.send(UiEvent::ConfigUpdated {
            config: self.cfg.clone(),
            toast: Some(message),
        });
    }

    fn run(&mut self, tid: u32) {
        let warnings = self.configure_shortcuts();
        if !warnings.is_empty() {
            self.ui.toast("Hotkey Conflict", warnings.join("\n"), true);
        }
        self.listen(tid);
        let mut msg = MSG::default();
        // SAFETY: The tray and hotkey windows belong to this thread.
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                match msg.message {
                    WM_TOGGLE_PRINT_SCREEN => self.handle_toggle_print_screen(),
                    WM_TOGGLE_SSH_TUNNEL => self.handle_toggle_ssh_tunnel(),
                    WM_TOGGLE_AUTOSTART => self.handle_toggle_autostart(),
                    WM_RELOAD_CONFIG => self.handle_reload_config(),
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
            primary: AtomicU32::new(1),
            copy: AtomicU32::new(2),
            translate: AtomicU32::new(3),
            ask: AtomicU32::new(4),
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
            ..Default::default()
        };
        let ids = |cfg: &AppConfig, active| {
            slots
                .fallback_bindings(cfg, active)
                .into_iter()
                .map(|b| b.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&cfg, false), [1, 2, 3, 4]);
        assert_eq!(ids(&cfg, true), [3, 4]);
        cfg.hotkey = "Ctrl+PrintScreen".into();
        cfg.quick_copy_hotkey = None;
        cfg.quick_translate_hotkey = Some("Invalid".into());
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
    }
}
