use crate::autostart;
use crate::config::{self, AppConfig};
use crate::hotkey::{
    fallback_shortcut_from_spec, is_bare_print_screen_spec, mark_native_shortcut_delivery,
    FallbackShortcut, HotkeyRegistration, PrintScreenHook, ShortcutFallbackHook,
};
use crate::snip::SnipMode;
use crate::ui::brand::build_tray_icon;
use crate::ui::{wake_ui, EguiContextSlot, UiEvent};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PostQuitMessage, PostThreadMessageW, TranslateMessage, MSG,
    WM_APP,
};

const WM_RELOAD_CONFIG: u32 = WM_APP + 1;
const WM_SHUTDOWN_TRAY: u32 = WM_APP + 2;
const WM_TOGGLE_AUTOSTART: u32 = WM_APP + 3;
const WM_TOGGLE_SSH_TUNNEL: u32 = WM_APP + 4;
const WM_TOGGLE_PRINT_SCREEN: u32 = WM_APP + 5;

fn fallback_bindings(
    cfg: &AppConfig,
    print_screen_active: bool,
    active_id: u32,
    quick_copy_id: u32,
    quick_translate_id: u32,
    quick_ask_id: u32,
) -> Vec<FallbackShortcut> {
    let mut bindings = Vec::new();
    if active_id != 0
        && !(print_screen_active && is_bare_print_screen_spec(&cfg.hotkey))
        && let Some(binding) = fallback_shortcut_from_spec(&cfg.hotkey, active_id)
    {
        bindings.push(binding);
    }
    if quick_copy_id != 0
        && !(print_screen_active
            && cfg
                .quick_copy_hotkey
                .as_deref()
                .is_some_and(is_bare_print_screen_spec))
        && let Some(spec) = cfg.quick_copy_hotkey.as_deref()
        && let Some(binding) = fallback_shortcut_from_spec(spec, quick_copy_id)
    {
        bindings.push(binding);
    }
    if quick_translate_id != 0
        && let Some(spec) = cfg.quick_translate_hotkey.as_deref()
        && let Some(binding) = fallback_shortcut_from_spec(spec, quick_translate_id)
    {
        bindings.push(binding);
    }
    if quick_ask_id != 0
        && let Some(spec) = cfg.quick_ask_hotkey.as_deref()
        && let Some(binding) = fallback_shortcut_from_spec(spec, quick_ask_id)
    {
        bindings.push(binding);
    }
    bindings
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

fn send_toast(
    ui_tx: &Sender<UiEvent>,
    egui_slot: &EguiContextSlot,
    title: impl Into<String>,
    message: impl Into<String>,
    is_warning: bool,
) {
    let _ = ui_tx.send(UiEvent::ShowToast {
        title: title.into(),
        message: message.into(),
        is_warning,
    });
    wake_ui(egui_slot);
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

            let initial_auto_start =
                initial_config.auto_start && autostart::is_enabled().unwrap_or(false);
            let initial_ssh_enabled = initial_config
                .ssh_tunnel
                .as_ref()
                .is_some_and(|t| t.enabled && t.is_configured());
            let mut latest_config = initial_config.clone();

            let initial_prtsc_fast_copy = initial_config
                .quick_copy_hotkey
                .as_deref()
                .is_some_and(is_bare_print_screen_spec);
            let initial_label = format_hotkey_label(
                &initial_config.hotkey,
                initial_config.override_print_screen && !initial_prtsc_fast_copy,
            );
            let trigger_item = MenuItem::new(format!("New Snip ({initial_label})"), true, None);
            let fast_copy_label = if initial_config.override_print_screen && initial_prtsc_fast_copy
            {
                "Fast Copy Snip (PrtSc)".to_string()
            } else {
                initial_config
                    .quick_copy_hotkey
                    .as_deref()
                    .map(|hk| format!("Fast Copy Snip ({hk})"))
                    .unwrap_or_else(|| "Fast Copy Snip".to_string())
            };
            let fast_copy_item = MenuItem::new(fast_copy_label, true, None);
            let quick_ask_label = initial_config
                .quick_ask_hotkey
                .as_deref()
                .map(|hk| format!("Quick AI Ask ({hk})"))
                .unwrap_or_else(|| "Quick AI Ask".to_string());
            let quick_ask_item = MenuItem::new(quick_ask_label, true, None);
            let close_pins_item = MenuItem::new("Close All Pinned Screenshots", true, None);
            let open_snips_item = MenuItem::new("Open Screenshots Folder", true, None);
            let print_screen_item = CheckMenuItem::new(
                "Use PrintScreen Key",
                true,
                initial_config.override_print_screen,
                None,
            );
            let ssh_tunnel_item =
                CheckMenuItem::new("SSH Proxy Tunnel", true, initial_ssh_enabled, None);
            let auto_start_item =
                CheckMenuItem::new("Start with Windows", true, initial_auto_start, None);
            let open_cfg_item = MenuItem::new("Open config.json", true, None);
            let reload_cfg_item = MenuItem::new("Reload config", true, None);
            let quit_item = MenuItem::new("Quit", true, None);

            let trigger_id = trigger_item.id().clone();
            let fast_copy_id = fast_copy_item.id().clone();
            let quick_ask_id = quick_ask_item.id().clone();
            let close_pins_id = close_pins_item.id().clone();
            let open_snips_id = open_snips_item.id().clone();
            let print_screen_id = print_screen_item.id().clone();
            let ssh_tunnel_id = ssh_tunnel_item.id().clone();
            let auto_start_id = auto_start_item.id().clone();
            let open_cfg_id = open_cfg_item.id().clone();
            let reload_cfg_id = reload_cfg_item.id().clone();
            let quit_id = quit_item.id().clone();

            let menu = Menu::new();
            let _ = menu.append(&trigger_item);
            let _ = menu.append(&fast_copy_item);
            let _ = menu.append(&quick_ask_item);
            let _ = menu.append(&close_pins_item);
            let _ = menu.append(&open_snips_item);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&print_screen_item);
            let _ = menu.append(&ssh_tunnel_item);
            let _ = menu.append(&auto_start_item);
            let _ = menu.append(&open_cfg_item);
            let _ = menu.append(&reload_cfg_item);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&quit_item);

            let icon = build_tray_icon();
            let tray = match TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_tooltip(format!("Reticle ({initial_label})"))
                .with_icon(icon)
                .build()
            {
                Ok(t) => t,
                Err(e) => {
                    log::error!("Failed to build system tray icon: {e}");
                    send_toast(
                        &ui_tx,
                        &egui_slot,
                        "Tray Icon Error",
                        format!("Could not create Windows tray icon: {e}"),
                        true,
                    );
                    return;
                }
            };

            let mut hotkey_reg = match HotkeyRegistration::new() {
                Ok(reg) => Some(reg),
                Err(e) => {
                    log::warn!("GlobalHotkeyManager init failed: {e}");
                    send_toast(
                        &ui_tx,
                        &egui_slot,
                        "Hotkey Unavailable",
                        format!("{e}. Use the system tray menu to trigger snips."),
                        true,
                    );
                    None
                }
            };

            let print_screen_fast_copy = Arc::new(std::sync::atomic::AtomicBool::new(
                initial_config
                    .quick_copy_hotkey
                    .as_deref()
                    .is_some_and(is_bare_print_screen_spec),
            ));
            let mut print_screen_hook: Option<PrintScreenHook> = None;
            let sync_print_screen_hook =
                |hook_slot: &mut Option<PrintScreenHook>, desired: bool| -> Result<(), String> {
                    if desired {
                        if hook_slot.is_none() {
                            let hook_ui_tx = ui_tx.clone();
                            let hook_egui_slot = Arc::clone(&egui_slot);
                            let hook_fast_copy = Arc::clone(&print_screen_fast_copy);
                            let hook = PrintScreenHook::install(move || {
                                let mode = if hook_fast_copy.load(Ordering::SeqCst) {
                                    SnipMode::QuickCopy
                                } else {
                                    SnipMode::Interactive
                                };
                                log::info!("PrintScreen hook triggered {mode:?} snip");
                                let _ = hook_ui_tx.send(UiEvent::TriggerSnip(mode));
                                wake_ui(&hook_egui_slot);
                            })
                            .map_err(|e| e.to_string())?;
                            *hook_slot = Some(hook);
                            log::info!("Installed low-level PrintScreen keyboard hook");
                        }
                    } else if hook_slot.take().is_some() {
                        log::info!("Removed low-level PrintScreen keyboard hook");
                    }
                    Ok(())
                };

            let active_hotkey_id = Arc::new(AtomicU32::new(0));
            let quick_copy_hotkey_id = Arc::new(AtomicU32::new(0));
            let quick_translate_hotkey_id = Arc::new(AtomicU32::new(0));
            let quick_ask_hotkey_id = Arc::new(AtomicU32::new(0));
            #[allow(clippy::too_many_arguments)]
            let register_and_report = |reg: &mut Option<HotkeyRegistration>,
                                       cfg: &AppConfig,
                                       tray_icon: &tray_icon::TrayIcon,
                                       trigger_menu_item: &MenuItem,
                                       fast_copy_menu_item: &MenuItem,
                                       quick_ask_menu_item: &MenuItem,
                                       id_slot: &Arc<AtomicU32>,
                                       fast_copy_id_slot: &Arc<AtomicU32>,
                                       quick_id_slot: &Arc<AtomicU32>,
                                       quick_ask_id_slot: &Arc<AtomicU32>,
                                       print_screen_active: bool| {
                let mut warnings = Vec::new();
                let prtsc_for_fast_copy = cfg
                    .quick_copy_hotkey
                    .as_deref()
                    .is_some_and(is_bare_print_screen_spec);
                print_screen_fast_copy.store(prtsc_for_fast_copy, Ordering::SeqCst);

                if let Some(manager) = reg.as_mut() {
                    let spec = &cfg.hotkey;
                    if print_screen_active && is_bare_print_screen_spec(spec) {
                        manager.clear_primary();
                        id_slot.store(0, Ordering::SeqCst);
                        update_tray_hotkey_labels(tray_icon, trigger_menu_item, spec, false, true);
                        log::info!("Primary hotkey '{spec}' handled by PrintScreen keyboard hook");
                    } else {
                        match manager.register_from_str(spec) {
                            Ok(hk) => {
                                id_slot.store(hk.id(), Ordering::SeqCst);
                                update_tray_hotkey_labels(
                                    tray_icon,
                                    trigger_menu_item,
                                    spec,
                                    true,
                                    print_screen_active && !prtsc_for_fast_copy,
                                );
                                log::info!("Registered global hotkey: {spec} (id={})", hk.id());
                            }
                            Err(err) => {
                                id_slot.store(0, Ordering::SeqCst);
                                update_tray_hotkey_labels(
                                    tray_icon,
                                    trigger_menu_item,
                                    spec,
                                    false,
                                    print_screen_active && !prtsc_for_fast_copy,
                                );
                                log::warn!("Hotkey conflict for '{spec}': {err}");
                                warnings.push(format!(
                                    "{err}.\nOpen config.json from the tray menu to choose another hotkey (e.g. \"Ctrl+Alt+O\")."
                                ));
                            }
                        }
                    }

                    if print_screen_active && prtsc_for_fast_copy {
                        manager.clear_quick_copy();
                        fast_copy_id_slot.store(0, Ordering::SeqCst);
                        fast_copy_menu_item.set_text("Fast Copy Snip (PrtSc)");
                        log::info!("Fast-copy hotkey handled by PrintScreen keyboard hook");
                    } else {
                        match manager.register_quick_copy_from_str(cfg.quick_copy_hotkey.as_deref()) {
                            Ok(Some(hk)) => {
                                fast_copy_id_slot.store(hk.id(), Ordering::SeqCst);
                                let label = cfg.quick_copy_hotkey.as_deref().unwrap_or("");
                                fast_copy_menu_item.set_text(format!("Fast Copy Snip ({label})"));
                                log::info!(
                                    "Registered fast-copy hotkey: {:?} (id={})",
                                    cfg.quick_copy_hotkey,
                                    hk.id()
                                );
                            }
                            Ok(None) => {
                                fast_copy_id_slot.store(0, Ordering::SeqCst);
                                fast_copy_menu_item.set_text("Fast Copy Snip");
                            }
                            Err(err) => {
                                fast_copy_id_slot.store(0, Ordering::SeqCst);
                                fast_copy_menu_item.set_text("Fast Copy Snip (hotkey conflict)");
                                log::warn!("Fast-copy hotkey error: {err}");
                                warnings.push(format!("Fast-copy hotkey failed: {err}"));
                            }
                        }
                    }

                    match manager.register_secondary_from_str(cfg.quick_translate_hotkey.as_deref()) {
                        Ok(Some(hk)) => {
                            quick_id_slot.store(hk.id(), Ordering::SeqCst);
                            log::info!(
                                "Registered quick-translate hotkey: {:?} (id={})",
                                cfg.quick_translate_hotkey,
                                hk.id()
                            );
                        }
                        Ok(None) => {
                            quick_id_slot.store(0, Ordering::SeqCst);
                        }
                        Err(err) => {
                            quick_id_slot.store(0, Ordering::SeqCst);
                            log::warn!("Quick-translate hotkey error: {err}");
                            warnings.push(format!("Quick-translate hotkey failed: {err}"));
                        }
                    }

                    match manager.register_quick_ask_from_str(cfg.quick_ask_hotkey.as_deref()) {
                        Ok(Some(hk)) => {
                            quick_ask_id_slot.store(hk.id(), Ordering::SeqCst);
                            let label = cfg.quick_ask_hotkey.as_deref().unwrap_or("");
                            quick_ask_menu_item.set_text(format!("Quick AI Ask ({label})"));
                            log::info!(
                                "Registered quick-ask hotkey: {:?} (id={})",
                                cfg.quick_ask_hotkey,
                                hk.id()
                            );
                        }
                        Ok(None) => {
                            quick_ask_id_slot.store(0, Ordering::SeqCst);
                            quick_ask_menu_item.set_text("Quick AI Ask");
                        }
                        Err(err) => {
                            quick_ask_id_slot.store(0, Ordering::SeqCst);
                            quick_ask_menu_item.set_text("Quick AI Ask (hotkey conflict)");
                            log::warn!("Quick-ask hotkey error: {err}");
                            warnings.push(format!("Quick-ask hotkey failed: {err}"));
                        }
                    }
                }
                if warnings.is_empty() {
                    None
                } else {
                    Some(warnings.join("\n"))
                }
            };

            let mut startup_warnings = Vec::new();
            if let Err(err) =
                sync_print_screen_hook(&mut print_screen_hook, initial_config.override_print_screen)
            {
                log::warn!("Failed to install PrintScreen hook on startup: {err}");
                print_screen_item.set_checked(false);
                startup_warnings.push(format!("PrintScreen override failed: {err}"));
            }
            if let Some(warning) = register_and_report(
                &mut hotkey_reg,
                &initial_config,
                &tray,
                &trigger_item,
                &fast_copy_item,
                &quick_ask_item,
                &active_hotkey_id,
                &quick_copy_hotkey_id,
                &quick_translate_hotkey_id,
                &quick_ask_hotkey_id,
                print_screen_hook.is_some(),
            ) {
                startup_warnings.push(warning);
            }
            if !startup_warnings.is_empty() {
                send_toast(&ui_tx, &egui_slot, "Hotkey Conflict", startup_warnings.join("\n"), true);
            }

            // RegisterHotKey can be swallowed while an elevated Task Manager window owns
            // focus. Keep a low-level fallback for the same chords and deduplicate whichever
            // path wins the race.
            let fallback_ui_tx = ui_tx.clone();
            let fallback_egui_slot = Arc::clone(&egui_slot);
            let fallback_active_id = Arc::clone(&active_hotkey_id);
            let fallback_fast_copy_id = Arc::clone(&quick_copy_hotkey_id);
            let fallback_quick_id = Arc::clone(&quick_translate_hotkey_id);
            let fallback_quick_ask_id = Arc::clone(&quick_ask_hotkey_id);
            let mut shortcut_hook = match ShortcutFallbackHook::install(
                fallback_bindings(
                    &latest_config,
                    print_screen_hook.is_some(),
                    active_hotkey_id.load(Ordering::SeqCst),
                    quick_copy_hotkey_id.load(Ordering::SeqCst),
                    quick_translate_hotkey_id.load(Ordering::SeqCst),
                    quick_ask_hotkey_id.load(Ordering::SeqCst),
                ),
                move |event_id| {
                    let primary = fallback_active_id.load(Ordering::SeqCst);
                    let fast_copy = fallback_fast_copy_id.load(Ordering::SeqCst);
                    let quick = fallback_quick_id.load(Ordering::SeqCst);
                    let quick_ask = fallback_quick_ask_id.load(Ordering::SeqCst);
                    let event = if event_id == primary {
                        Some(UiEvent::TriggerSnip(SnipMode::Interactive))
                    } else if event_id == fast_copy {
                        Some(UiEvent::TriggerSnip(SnipMode::QuickCopy))
                    } else if event_id == quick {
                        Some(UiEvent::TriggerSnip(SnipMode::QuickTranslate))
                    } else if event_id == quick_ask {
                        Some(UiEvent::TriggerQuickAsk)
                    } else {
                        None
                    };
                    if let Some(event) = event {
                        let _ = fallback_ui_tx.send(event);
                        wake_ui(&fallback_egui_slot);
                    }
                },
            ) {
                Ok(hook) => {
                    log::info!("Installed low-level shortcut fallback hook");
                    Some(hook)
                }
                Err(err) => {
                    log::warn!("Failed to install low-level shortcut fallback hook: {err}");
                    None
                }
            };

            // Menu event callback (runs synchronously inside Win32 message dispatch)
            let menu_ui_tx = ui_tx.clone();
            let menu_egui_slot = Arc::clone(&egui_slot);
            let menu_cfg_path = config_path.clone();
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
                    let _ = menu_ui_tx.send(ev);
                    wake_ui(&menu_egui_slot);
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

            // Left-click on tray icon directly triggers interactive snip (right-click opens menu).
            let click_ui_tx = ui_tx.clone();
            let click_egui_slot = Arc::clone(&egui_slot);
            TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    let _ = click_ui_tx.send(UiEvent::TriggerSnip(SnipMode::Interactive));
                    wake_ui(&click_egui_slot);
                }
            }));

            // Global hotkey callback
            let hk_ui_tx = ui_tx.clone();
            let hk_egui_slot = Arc::clone(&egui_slot);
            let hk_id_slot = Arc::clone(&active_hotkey_id);
            let hk_fast_copy_id_slot = Arc::clone(&quick_copy_hotkey_id);
            let hk_quick_id_slot = Arc::clone(&quick_translate_hotkey_id);
            let hk_quick_ask_id_slot = Arc::clone(&quick_ask_hotkey_id);
            GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                if event.state == HotKeyState::Pressed {
                    if !mark_native_shortcut_delivery(event.id) {
                        log::debug!(
                            "Skipping duplicate native hotkey delivery (event_id={})",
                            event.id
                        );
                        return;
                    }
                    let primary = hk_id_slot.load(Ordering::SeqCst);
                    let fast_copy = hk_fast_copy_id_slot.load(Ordering::SeqCst);
                    let quick = hk_quick_id_slot.load(Ordering::SeqCst);
                    let quick_ask = hk_quick_ask_id_slot.load(Ordering::SeqCst);
                    log::info!(
                        "Global hotkey pressed (event_id={}, primary={}, fast_copy={}, quick={}, quick_ask={})",
                        event.id,
                        primary,
                        fast_copy,
                        quick,
                        quick_ask
                    );
                    if primary != 0 && event.id == primary {
                        let _ = hk_ui_tx.send(UiEvent::TriggerSnip(SnipMode::Interactive));
                        wake_ui(&hk_egui_slot);
                    } else if fast_copy != 0 && event.id == fast_copy {
                        let _ = hk_ui_tx.send(UiEvent::TriggerSnip(SnipMode::QuickCopy));
                        wake_ui(&hk_egui_slot);
                    } else if quick != 0 && event.id == quick {
                        let _ = hk_ui_tx.send(UiEvent::TriggerSnip(SnipMode::QuickTranslate));
                        wake_ui(&hk_egui_slot);
                    } else if quick_ask != 0 && event.id == quick_ask {
                        let _ = hk_ui_tx.send(UiEvent::TriggerQuickAsk);
                        wake_ui(&hk_egui_slot);
                    }
                }
            }));

            // Standard Win32 message pump for tray-icon + global-hotkey
            let mut msg = MSG::default();
            // SAFETY: Standard Win32 message loop for the tray thread.
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    match msg.message {
                        WM_TOGGLE_PRINT_SCREEN => {
                            let desired = print_screen_item.is_checked();
                            match sync_print_screen_hook(&mut print_screen_hook, desired) {
                                Ok(()) => {
                                    let mut updated = config::load_or_create_at(&config_path)
                                        .unwrap_or_else(|_| latest_config.clone());
                                    updated.override_print_screen = desired;
                                    let save_err = updated.save_to(&config_path).err();
                                    latest_config = updated.clone();
                                    let prtsc_for_fast = updated
                                        .quick_copy_hotkey
                                        .as_deref()
                                        .is_some_and(is_bare_print_screen_spec);
                                    if is_bare_print_screen_spec(&updated.hotkey) || prtsc_for_fast {
                                        let _ = register_and_report(
                                            &mut hotkey_reg,
                                            &updated,
                                            &tray,
                                            &trigger_item,
                                            &fast_copy_item,
                                            &quick_ask_item,
                                            &active_hotkey_id,
                                            &quick_copy_hotkey_id,
                                            &quick_translate_hotkey_id,
                                            &quick_ask_hotkey_id,
                                            print_screen_hook.is_some(),
                                        );
                                    } else {
                                        update_tray_hotkey_labels(
                                            &tray,
                                            &trigger_item,
                                            &updated.hotkey,
                                            active_hotkey_id.load(Ordering::SeqCst) != 0,
                                            print_screen_hook.is_some(),
                                        );
                                    }
                                    if let Some(hook) = shortcut_hook.as_mut() {
                                        hook.update(fallback_bindings(
                                            &updated,
                                            print_screen_hook.is_some(),
                                            active_hotkey_id.load(Ordering::SeqCst),
                                            quick_copy_hotkey_id.load(Ordering::SeqCst),
                                            quick_translate_hotkey_id.load(Ordering::SeqCst),
                                            quick_ask_hotkey_id.load(Ordering::SeqCst),
                                        ));
                                    }
                                    let _ = ui_tx.send(UiEvent::ConfigUpdated {
                                        config: updated,
                                        toast: None,
                                    });
                                    let (ok_msg, warn_prefix) = (
                                        if desired && prtsc_for_fast {
                                            "Enabled — PrintScreen now triggers Fast Copy Snip."
                                        } else if desired {
                                            "Enabled — PrintScreen now triggers Reticle."
                                        } else {
                                            "Disabled — restored default Windows PrintScreen behavior."
                                        },
                                        "Updated PrintScreen override, but could not save config.json",
                                    );
                                    match save_err {
                                        Some(err) => send_toast(&ui_tx, &egui_slot, "PrintScreen Key", format!("{warn_prefix}: {err}"), true),
                                        None => send_toast(&ui_tx, &egui_slot, "PrintScreen Key", ok_msg, false),
                                    }
                                }
                                Err(err) => {
                                    log::warn!("Failed to toggle PrintScreen override to {desired}: {err}");
                                    print_screen_item.set_checked(!desired);
                                    send_toast(&ui_tx, &egui_slot, "PrintScreen Key", format!("Could not install PrintScreen keyboard hook: {err}"), true);
                                }
                            }
                            continue;
                        }
                        WM_TOGGLE_SSH_TUNNEL => {
                            let desired = ssh_tunnel_item.is_checked();
                            let mut updated = config::load_or_create_at(&config_path)
                                .unwrap_or_else(|_| latest_config.clone());
                            let Some(tunnel) = updated.ssh_tunnel.as_mut().filter(|t| t.is_configured()) else {
                                ssh_tunnel_item.set_checked(false);
                                send_toast(&ui_tx, &egui_slot, "SSH Proxy Tunnel", "Add an \"ssh_tunnel\" entry in config.json first (Open config.json from the tray menu).", true);
                                continue;
                            };
                            tunnel.enabled = desired;
                            let (host, local_port) = (tunnel.host.clone(), tunnel.local_port);
                            let save_err = updated.save_to(&config_path).err();
                            latest_config = updated.clone();
                            let _ = ui_tx.send(UiEvent::ConfigUpdated { config: updated, toast: None });
                            match save_err {
                                Some(err) => send_toast(&ui_tx, &egui_slot, "SSH Proxy Tunnel", format!("Toggled tunnel, but could not save config.json: {err}"), true),
                                None => send_toast(
                                    &ui_tx,
                                    &egui_slot,
                                    "SSH Proxy Tunnel",
                                    if desired {
                                        format!("On — routing Reticle via {host} (127.0.0.1:{local_port}).")
                                    } else {
                                        "Off — hidden SSH tunnel stopped; using direct connection.".to_string()
                                    },
                                    false,
                                ),
                            }
                            continue;
                        }
                        WM_TOGGLE_AUTOSTART => {
                            let desired = auto_start_item.is_checked();
                            match autostart::set_enabled(desired) {
                                Ok(()) => {
                                    let mut updated = config::load_or_create_at(&config_path)
                                        .unwrap_or_else(|_| latest_config.clone());
                                    updated.auto_start = desired;
                                    let save_err = updated.save_to(&config_path).err();
                                    latest_config = updated.clone();
                                    let _ = ui_tx.send(UiEvent::ConfigUpdated { config: updated, toast: None });
                                    match save_err {
                                        Some(err) => send_toast(&ui_tx, &egui_slot, "Start with Windows", format!("Updated Windows startup, but could not save config.json: {err}"), true),
                                        None => send_toast(
                                            &ui_tx,
                                            &egui_slot,
                                            "Start with Windows",
                                            if desired {
                                                "Enabled — Reticle will launch quietly in the tray when you sign in."
                                            } else {
                                                "Disabled — Reticle will no longer start automatically at sign-in."
                                            },
                                            false,
                                        ),
                                    }
                                }
                                Err(err) => {
                                    log::warn!("Failed to toggle auto-start to {desired}: {err}");
                                    auto_start_item.set_checked(!desired);
                                    send_toast(&ui_tx, &egui_slot, "Start with Windows", format!("Could not update Windows startup entry: {err}"), true);
                                }
                            }
                            continue;
                        }
                        WM_RELOAD_CONFIG => {
                            match config::load_or_create_at(&config_path) {
                                Ok(new_cfg) => {
                                    latest_config = new_cfg.clone();
                                    let mut warns = Vec::new();
                                    match sync_print_screen_hook(&mut print_screen_hook, new_cfg.override_print_screen) {
                                        Ok(()) => print_screen_item.set_checked(new_cfg.override_print_screen),
                                        Err(err) => {
                                            print_screen_item.set_checked(print_screen_hook.is_some());
                                            warns.push(format!("PrintScreen override failed: {err}"));
                                        }
                                    }
                                    if let Some(hk_warn) = register_and_report(
                                        &mut hotkey_reg,
                                        &new_cfg,
                                        &tray,
                                        &trigger_item,
                                        &fast_copy_item,
                                        &quick_ask_item,
                                        &active_hotkey_id,
                                        &quick_copy_hotkey_id,
                                        &quick_translate_hotkey_id,
                                        &quick_ask_hotkey_id,
                                        print_screen_hook.is_some(),
                                    ) {
                                        warns.push(hk_warn);
                                    }
                                    if let Some(hook) = shortcut_hook.as_mut() {
                                        hook.update(fallback_bindings(
                                            &new_cfg,
                                            print_screen_hook.is_some(),
                                            active_hotkey_id.load(Ordering::SeqCst),
                                            quick_copy_hotkey_id.load(Ordering::SeqCst),
                                            quick_translate_hotkey_id.load(Ordering::SeqCst),
                                            quick_ask_hotkey_id.load(Ordering::SeqCst),
                                        ));
                                    }
                                    match autostart::sync(new_cfg.auto_start) {
                                        Ok(()) => auto_start_item.set_checked(new_cfg.auto_start),
                                        Err(err) => {
                                            auto_start_item.set_checked(autostart::is_enabled().unwrap_or(false));
                                            warns.push(format!("Auto-start sync failed: {err}"));
                                        }
                                    }
                                    ssh_tunnel_item.set_checked(
                                        new_cfg.ssh_tunnel.as_ref().is_some_and(|t| t.enabled && t.is_configured()),
                                    );
                                    let toast = if warns.is_empty() {
                                        Some("Configuration reloaded successfully.".to_string())
                                    } else {
                                        Some(warns.join("\n"))
                                    };
                                    let _ = ui_tx.send(UiEvent::ConfigUpdated { config: new_cfg, toast });
                                    wake_ui(&egui_slot);
                                }
                                Err(err) => {
                                    log::warn!("Failed to reload config: {err}");
                                    send_toast(&ui_tx, &egui_slot, "Config Error", format!("Could not parse config.json: {err}"), true);
                                }
                            }
                            continue;
                        }
                        WM_SHUTDOWN_TRAY => {
                            PostQuitMessage(0);
                            continue;
                        }
                        _ => {}
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            // Cleanly unregister handlers before thread exits.
            TrayIconEvent::set_event_handler::<fn(TrayIconEvent)>(None);
            MenuEvent::set_event_handler::<fn(MenuEvent)>(None);
            GlobalHotKeyEvent::set_event_handler::<fn(GlobalHotKeyEvent)>(None);
            drop(print_screen_hook);
            drop(hotkey_reg);
            drop(tray);
        })
        .expect("spawn tray-hotkey-loop thread");

    TrayController { thread_id }
}

#[cfg(test)]
mod tests {
    use super::*;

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
