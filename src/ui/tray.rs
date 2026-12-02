use crate::autostart;
use crate::config::{self, AppConfig};
use crate::hotkey::{is_bare_print_screen_spec, HotkeyRegistration, PrintScreenHook};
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

#[derive(Clone)]
pub struct TrayController {
    thread_id: Arc<AtomicU32>,
}

impl TrayController {
    pub fn request_shutdown(&self) {
        let tid = self.thread_id.load(Ordering::SeqCst);
        if tid != 0 {
            // SAFETY: Posting an application-defined message to our own tray worker thread.
            unsafe {
                let _ = PostThreadMessageW(tid, WM_SHUTDOWN_TRAY, Default::default(), Default::default());
            }
        }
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
                    let _ = ui_tx.send(UiEvent::ShowToast {
                        title: "Tray Icon Error".to_string(),
                        message: format!("Could not create Windows tray icon: {e}"),
                        is_warning: true,
                    });
                    wake_ui(&egui_slot);
                    return;
                }
            };

            let mut hotkey_reg = match HotkeyRegistration::new() {
                Ok(reg) => Some(reg),
                Err(e) => {
                    log::warn!("GlobalHotkeyManager init failed: {e}");
                    let _ = ui_tx.send(UiEvent::ShowToast {
                        title: "Hotkey Unavailable".to_string(),
                        message: format!(
                            "{e}. Use the system tray menu to trigger snips."
                        ),
                        is_warning: true,
                    });
                    wake_ui(&egui_slot);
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
            let register_and_report = |reg: &mut Option<HotkeyRegistration>,
                                       cfg: &AppConfig,
                                       tray_icon: &tray_icon::TrayIcon,
                                       trigger_menu_item: &MenuItem,
                                       fast_copy_menu_item: &MenuItem,
                                       id_slot: &Arc<AtomicU32>,
                                       fast_copy_id_slot: &Arc<AtomicU32>,
                                       quick_id_slot: &Arc<AtomicU32>,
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
                &active_hotkey_id,
                &quick_copy_hotkey_id,
                &quick_translate_hotkey_id,
                print_screen_hook.is_some(),
            ) {
                startup_warnings.push(warning);
            }
            if !startup_warnings.is_empty() {
                let _ = ui_tx.send(UiEvent::ShowToast {
                    title: "Hotkey Conflict".to_string(),
                    message: startup_warnings.join("\n"),
                    is_warning: true,
                });
                wake_ui(&egui_slot);
            }

            // Menu event callback (runs synchronously inside Win32 message dispatch)
            let menu_ui_tx = ui_tx.clone();
            let menu_egui_slot = Arc::clone(&egui_slot);
            let menu_cfg_path = config_path.clone();
            MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
                if event.id == trigger_id {
                    let _ = menu_ui_tx.send(UiEvent::TriggerSnip(SnipMode::Interactive));
                    wake_ui(&menu_egui_slot);
                } else if event.id == fast_copy_id {
                    let _ = menu_ui_tx.send(UiEvent::TriggerSnip(SnipMode::QuickCopy));
                    wake_ui(&menu_egui_slot);
                } else if event.id == close_pins_id {
                    let _ = menu_ui_tx.send(UiEvent::CloseAllPins);
                    wake_ui(&menu_egui_slot);
                } else if event.id == open_snips_id {
                    let _ = menu_ui_tx.send(UiEvent::OpenScreenshotsFolder);
                    wake_ui(&menu_egui_slot);
                } else if event.id == print_screen_id {
                    // SAFETY: Posts PrintScreen toggle message to this tray thread's own message queue.
                    unsafe {
                        let _ = PostThreadMessageW(
                            current_tid,
                            WM_TOGGLE_PRINT_SCREEN,
                            Default::default(),
                            Default::default(),
                        );
                    }
                } else if event.id == ssh_tunnel_id {
                    // SAFETY: Posts SSH tunnel toggle message to this tray thread's own message queue.
                    unsafe {
                        let _ = PostThreadMessageW(
                            current_tid,
                            WM_TOGGLE_SSH_TUNNEL,
                            Default::default(),
                            Default::default(),
                        );
                    }
                } else if event.id == auto_start_id {
                    // SAFETY: Posts auto-start toggle message to this tray thread's own message queue.
                    unsafe {
                        let _ = PostThreadMessageW(
                            current_tid,
                            WM_TOGGLE_AUTOSTART,
                            Default::default(),
                            Default::default(),
                        );
                    }
                } else if event.id == open_cfg_id {
                    let _ = menu_ui_tx.send(UiEvent::OpenConfigRequested(menu_cfg_path.clone()));
                    wake_ui(&menu_egui_slot);
                } else if event.id == reload_cfg_id {
                    // SAFETY: Posts reload message to this tray thread's own message queue.
                    unsafe {
                        let _ = PostThreadMessageW(
                            current_tid,
                            WM_RELOAD_CONFIG,
                            Default::default(),
                            Default::default(),
                        );
                    }
                } else if event.id == quit_id {
                    let _ = menu_ui_tx.send(UiEvent::Quit);
                    wake_ui(&menu_egui_slot);
                    // SAFETY: Ends the tray Win32 message loop.
                    unsafe {
                        PostQuitMessage(0);
                    }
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
            GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                if event.state == HotKeyState::Pressed {
                    let primary = hk_id_slot.load(Ordering::SeqCst);
                    let fast_copy = hk_fast_copy_id_slot.load(Ordering::SeqCst);
                    let quick = hk_quick_id_slot.load(Ordering::SeqCst);
                    log::info!(
                        "Global hotkey pressed (event_id={}, primary={}, fast_copy={}, quick={})",
                        event.id,
                        primary,
                        fast_copy,
                        quick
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
                    }
                }
            }));

            // Standard Win32 message pump for tray-icon + global-hotkey
            let mut msg = MSG::default();
            // SAFETY: Standard Win32 message loop for the tray thread.
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    if msg.message == WM_TOGGLE_PRINT_SCREEN {
                        // `muda` toggles CheckMenuItem state before emitting MenuEvent.
                        let desired = print_screen_item.is_checked();
                        match sync_print_screen_hook(&mut print_screen_hook, desired) {
                            Ok(()) => {
                                let mut updated = config::load_or_create_at(&config_path)
                                    .unwrap_or_else(|_| latest_config.clone());
                                updated.override_print_screen = desired;
                                let save_err = updated.save_to(&config_path).err();
                                latest_config = updated.clone();
                                if is_bare_print_screen_spec(&updated.hotkey)
                                    || updated
                                        .quick_copy_hotkey
                                        .as_deref()
                                        .is_some_and(is_bare_print_screen_spec)
                                {
                                    let _ = register_and_report(
                                        &mut hotkey_reg,
                                        &updated,
                                        &tray,
                                        &trigger_item,
                                        &fast_copy_item,
                                        &active_hotkey_id,
                                        &quick_copy_hotkey_id,
                                        &quick_translate_hotkey_id,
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
                                let _ = ui_tx.send(UiEvent::ConfigUpdated {
                                    config: updated,
                                    toast: None,
                                });
                                if let Some(err) = save_err {
                                    log::warn!(
                                        "PrintScreen override toggled, but saving config.json failed: {err}"
                                    );
                                    let _ = ui_tx.send(UiEvent::ShowToast {
                                        title: "PrintScreen Key".to_string(),
                                        message: format!(
                                            "Updated PrintScreen override, but could not save config.json: {err}"
                                        ),
                                        is_warning: true,
                                    });
                                } else {
                                    let prtsc_for_fast = latest_config
                                        .quick_copy_hotkey
                                        .as_deref()
                                        .is_some_and(is_bare_print_screen_spec);
                                    let _ = ui_tx.send(UiEvent::ShowToast {
                                        title: "PrintScreen Key".to_string(),
                                        message: if desired {
                                            if prtsc_for_fast {
                                                "Enabled — PrintScreen now triggers Fast Copy Snip."
                                                    .to_string()
                                            } else {
                                                "Enabled — PrintScreen now triggers Reticle."
                                                    .to_string()
                                            }
                                        } else {
                                            "Disabled — restored default Windows PrintScreen behavior."
                                                .to_string()
                                        },
                                        is_warning: false,
                                    });
                                }
                                wake_ui(&egui_slot);
                            }
                            Err(err) => {
                                log::warn!("Failed to toggle PrintScreen override to {desired}: {err}");
                                print_screen_item.set_checked(!desired);
                                let _ = ui_tx.send(UiEvent::ShowToast {
                                    title: "PrintScreen Key".to_string(),
                                    message: format!(
                                        "Could not install PrintScreen keyboard hook: {err}"
                                    ),
                                    is_warning: true,
                                });
                                wake_ui(&egui_slot);
                            }
                        }
                        continue;
                    }
                    if msg.message == WM_TOGGLE_SSH_TUNNEL {
                        let desired = ssh_tunnel_item.is_checked();
                        let mut updated = config::load_or_create_at(&config_path)
                            .unwrap_or_else(|_| latest_config.clone());
                        let is_configured = updated
                            .ssh_tunnel
                            .as_ref()
                            .is_some_and(|t| t.is_configured());
                        if !is_configured {
                            ssh_tunnel_item.set_checked(false);
                            let _ = ui_tx.send(UiEvent::ShowToast {
                                title: "SSH Proxy Tunnel".to_string(),
                                message: "Add an \"ssh_tunnel\" entry in config.json first (Open config.json from the tray menu).".to_string(),
                                is_warning: true,
                            });
                            wake_ui(&egui_slot);
                            continue;
                        }
                        if let Some(ref mut tunnel) = updated.ssh_tunnel {
                            tunnel.enabled = desired;
                        }
                        let local_port = updated
                            .ssh_tunnel
                            .as_ref()
                            .map(|t| t.local_port)
                            .unwrap_or(1080);
                        let host = updated
                            .ssh_tunnel
                            .as_ref()
                            .map(|t| t.host.clone())
                            .unwrap_or_default();
                        let save_err = updated.save_to(&config_path).err();
                        latest_config = updated.clone();
                        let _ = ui_tx.send(UiEvent::ConfigUpdated {
                            config: updated,
                            toast: None,
                        });
                        if let Some(err) = save_err {
                            log::warn!("SSH tunnel toggled, but saving config.json failed: {err}");
                            let _ = ui_tx.send(UiEvent::ShowToast {
                                title: "SSH Proxy Tunnel".to_string(),
                                message: format!(
                                    "Toggled tunnel, but could not save config.json: {err}"
                                ),
                                is_warning: true,
                            });
                        } else {
                            let _ = ui_tx.send(UiEvent::ShowToast {
                                title: "SSH Proxy Tunnel".to_string(),
                                message: if desired {
                                    format!(
                                        "On — routing Reticle via {host} (127.0.0.1:{local_port})."
                                    )
                                } else {
                                    "Off — hidden SSH tunnel stopped; using direct connection."
                                        .to_string()
                                },
                                is_warning: false,
                            });
                        }
                        wake_ui(&egui_slot);
                        continue;
                    }
                    if msg.message == WM_TOGGLE_AUTOSTART {
                        // `muda` toggles CheckMenuItem state before emitting MenuEvent.
                        let desired = auto_start_item.is_checked();
                        match autostart::set_enabled(desired) {
                            Ok(()) => {
                                let mut updated = config::load_or_create_at(&config_path)
                                    .unwrap_or_else(|_| latest_config.clone());
                                updated.auto_start = desired;
                                let save_err = updated.save_to(&config_path).err();
                                latest_config = updated.clone();
                                let _ = ui_tx.send(UiEvent::ConfigUpdated {
                                    config: updated,
                                    toast: None,
                                });
                                if let Some(err) = save_err {
                                    log::warn!("Auto-start updated in Registry, but config save failed: {err}");
                                    let _ = ui_tx.send(UiEvent::ShowToast {
                                        title: "Start with Windows".to_string(),
                                        message: format!(
                                            "Updated Windows startup, but could not save config.json: {err}"
                                        ),
                                        is_warning: true,
                                    });
                                } else {
                                    let _ = ui_tx.send(UiEvent::ShowToast {
                                        title: "Start with Windows".to_string(),
                                        message: if desired {
                                            "Enabled — Reticle will launch quietly in the tray when you sign in."
                                                .to_string()
                                        } else {
                                            "Disabled — Reticle will no longer start automatically at sign-in."
                                                .to_string()
                                        },
                                        is_warning: false,
                                    });
                                }
                                wake_ui(&egui_slot);
                            }
                            Err(err) => {
                                log::warn!("Failed to toggle auto-start to {desired}: {err}");
                                auto_start_item.set_checked(!desired);
                                let _ = ui_tx.send(UiEvent::ShowToast {
                                    title: "Start with Windows".to_string(),
                                    message: format!("Could not update Windows startup entry: {err}"),
                                    is_warning: true,
                                });
                                wake_ui(&egui_slot);
                            }
                        }
                        continue;
                    }
                    if msg.message == WM_RELOAD_CONFIG {
                        match config::load_or_create_at(&config_path) {
                            Ok(new_cfg) => {
                                latest_config = new_cfg.clone();
                                let mut warn = None;
                                match sync_print_screen_hook(
                                    &mut print_screen_hook,
                                    new_cfg.override_print_screen,
                                ) {
                                    Ok(()) => {
                                        print_screen_item.set_checked(new_cfg.override_print_screen)
                                    }
                                    Err(err) => {
                                        log::warn!(
                                            "Failed to sync PrintScreen hook on reload: {err}"
                                        );
                                        print_screen_item.set_checked(print_screen_hook.is_some());
                                        warn = Some(format!("PrintScreen override failed: {err}"));
                                    }
                                }
                                if let Some(hk_warn) = register_and_report(
                                    &mut hotkey_reg,
                                    &new_cfg,
                                    &tray,
                                    &trigger_item,
                                    &fast_copy_item,
                                    &active_hotkey_id,
                                    &quick_copy_hotkey_id,
                                    &quick_translate_hotkey_id,
                                    print_screen_hook.is_some(),
                                ) {
                                    warn = Some(match warn {
                                        Some(existing) => format!("{existing}\n{hk_warn}"),
                                        None => hk_warn,
                                    });
                                }
                                match autostart::sync(new_cfg.auto_start) {
                                    Ok(()) => auto_start_item.set_checked(new_cfg.auto_start),
                                    Err(err) => {
                                        log::warn!("Failed to sync auto-start on reload: {err}");
                                        auto_start_item
                                            .set_checked(autostart::is_enabled().unwrap_or(false));
                                        let msg = format!("Auto-start sync failed: {err}");
                                        warn = Some(match warn {
                                            Some(existing) => format!("{existing}\n{msg}"),
                                            None => msg,
                                        });
                                    }
                                }
                                let ssh_on = new_cfg
                                    .ssh_tunnel
                                    .as_ref()
                                    .is_some_and(|t| t.enabled && t.is_configured());
                                ssh_tunnel_item.set_checked(ssh_on);
                                let _ = ui_tx.send(UiEvent::ConfigUpdated {
                                    config: new_cfg,
                                    toast: warn.or_else(|| {
                                        Some("Configuration reloaded successfully.".to_string())
                                    }),
                                });
                                wake_ui(&egui_slot);
                            }
                            Err(err) => {
                                log::warn!("Failed to reload config: {err}");
                                let _ = ui_tx.send(UiEvent::ShowToast {
                                    title: "Config Error".to_string(),
                                    message: format!("Could not parse config.json: {err}"),
                                    is_warning: true,
                                });
                                wake_ui(&egui_slot);
                            }
                        }
                        continue;
                    }
                    if msg.message == WM_SHUTDOWN_TRAY {
                        PostQuitMessage(0);
                        continue;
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
