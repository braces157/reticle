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
const WM_SET_RECORDING_ACTIVE: u32 = WM_APP + 6;
const WM_SET_RECORDING_IDLE: u32 = WM_APP + 7;

#[derive(Clone)]
struct HotkeySlots {
    active: Arc<AtomicU32>,
    quick_copy: Arc<AtomicU32>,
    quick_translate: Arc<AtomicU32>,
    quick_ask: Arc<AtomicU32>,
    record: Arc<AtomicU32>,
}

impl HotkeySlots {
    fn new() -> Self {
        Self {
            active: Arc::new(AtomicU32::new(0)),
            quick_copy: Arc::new(AtomicU32::new(0)),
            quick_translate: Arc::new(AtomicU32::new(0)),
            quick_ask: Arc::new(AtomicU32::new(0)),
            record: Arc::new(AtomicU32::new(0)),
        }
    }
}

fn fallback_bindings(
    cfg: &AppConfig,
    print_screen_active: bool,
    slots: &HotkeySlots,
) -> Vec<FallbackShortcut> {
    let active_id = slots.active.load(Ordering::SeqCst);
    let quick_copy_id = slots.quick_copy.load(Ordering::SeqCst);
    let quick_translate_id = slots.quick_translate.load(Ordering::SeqCst);
    let quick_ask_id = slots.quick_ask.load(Ordering::SeqCst);
    let record_id = slots.record.load(Ordering::SeqCst);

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
    if record_id != 0
        && !(print_screen_active
            && cfg
                .record_hotkey
                .as_deref()
                .is_some_and(is_bare_print_screen_spec))
        && let Some(spec) = cfg.record_hotkey.as_deref()
        && let Some(binding) = fallback_shortcut_from_spec(spec, record_id)
    {
        bindings.push(binding);
    }
    bindings
}

fn format_record_menu_label(spec: Option<&str>, recording: bool, conflict: bool) -> String {
    if recording {
        return match spec {
            Some(hk) if !hk.is_empty() && !conflict => format!("Stop Recording ({hk})"),
            _ => "Stop Recording".to_string(),
        };
    }
    if conflict {
        return "Record Screen (hotkey conflict)".to_string();
    }
    match spec {
        Some(hk) if !hk.is_empty() => format!("Record Screen ({hk})"),
        _ => "Record Screen".to_string(),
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
            let record_item = MenuItem::new(
                format_record_menu_label(initial_config.record_hotkey.as_deref(), false, false),
                true,
                None,
            );
            let quick_ask_label = initial_config
                .quick_ask_hotkey
                .as_deref()
                .map(|hk| format!("Quick AI Ask ({hk})"))
                .unwrap_or_else(|| "Quick AI Ask".to_string());
            let quick_ask_item = MenuItem::new(quick_ask_label, true, None);
            let close_pins_item = MenuItem::new("Close All Pinned Screenshots", true, None);
            let open_snips_item = MenuItem::new("Open Screenshots Folder", true, None);
            let open_recs_item = MenuItem::new("Open Recordings Folder", true, None);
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
            let record_menu_id = record_item.id().clone();
            let quick_ask_id = quick_ask_item.id().clone();
            let close_pins_id = close_pins_item.id().clone();
            let open_snips_id = open_snips_item.id().clone();
            let open_recs_id = open_recs_item.id().clone();
            let print_screen_id = print_screen_item.id().clone();
            let ssh_tunnel_id = ssh_tunnel_item.id().clone();
            let auto_start_id = auto_start_item.id().clone();
            let open_cfg_id = open_cfg_item.id().clone();
            let reload_cfg_id = reload_cfg_item.id().clone();
            let quit_id = quit_item.id().clone();

            let menu = Menu::new();
            let _ = menu.append(&trigger_item);
            let _ = menu.append(&fast_copy_item);
            let _ = menu.append(&record_item);
            let _ = menu.append(&quick_ask_item);
            let _ = menu.append(&close_pins_item);
            let _ = menu.append(&open_snips_item);
            let _ = menu.append(&open_recs_item);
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

            let slots = HotkeySlots::new();
            let mut recording_active = false;
            let mut record_hotkey_conflict = false;
            #[allow(clippy::too_many_arguments)]
            let register_and_report = |reg: &mut Option<HotkeyRegistration>,
                                       cfg: &AppConfig,
                                       tray_icon: &tray_icon::TrayIcon,
                                       trigger_menu_item: &MenuItem,
                                       fast_copy_menu_item: &MenuItem,
                                       record_menu_item: &MenuItem,
                                       quick_ask_menu_item: &MenuItem,
                                       slots: &HotkeySlots,
                                       print_screen_active: bool,
                                       is_recording: bool,
                                       record_conflict_out: &mut bool| {
                let mut warnings = Vec::new();
                *record_conflict_out = false;
                let prtsc_for_fast_copy = cfg
                    .quick_copy_hotkey
                    .as_deref()
                    .is_some_and(is_bare_print_screen_spec);
                print_screen_fast_copy.store(prtsc_for_fast_copy, Ordering::SeqCst);

                if let Some(manager) = reg.as_mut() {
                    // Release all existing slots first so swapping chords between slots (e.g.
                    // primary <-> record) validates against the new config without stale conflicts.
                    manager.clear_all();
                    let spec = &cfg.hotkey;
                    if print_screen_active && is_bare_print_screen_spec(spec) {
                        manager.clear_primary();
                        slots.active.store(0, Ordering::SeqCst);
                        update_tray_hotkey_labels(tray_icon, trigger_menu_item, spec, false, true);
                        log::info!("Primary hotkey '{spec}' handled by PrintScreen keyboard hook");
                    } else {
                        match manager.register_from_str(spec) {
                            Ok(hk) => {
                                slots.active.store(hk.id(), Ordering::SeqCst);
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
                                slots.active.store(0, Ordering::SeqCst);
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
                        slots.quick_copy.store(0, Ordering::SeqCst);
                        fast_copy_menu_item.set_text("Fast Copy Snip (PrtSc)");
                        log::info!("Fast-copy hotkey handled by PrintScreen keyboard hook");
                    } else {
                        match manager.register_quick_copy_from_str(cfg.quick_copy_hotkey.as_deref()) {
                            Ok(Some(hk)) => {
                                slots.quick_copy.store(hk.id(), Ordering::SeqCst);
                                let label = cfg.quick_copy_hotkey.as_deref().unwrap_or("");
                                fast_copy_menu_item.set_text(format!("Fast Copy Snip ({label})"));
                                log::info!(
                                    "Registered fast-copy hotkey: {:?} (id={})",
                                    cfg.quick_copy_hotkey,
                                    hk.id()
                                );
                            }
                            Ok(None) => {
                                slots.quick_copy.store(0, Ordering::SeqCst);
                                fast_copy_menu_item.set_text("Fast Copy Snip");
                            }
                            Err(err) => {
                                slots.quick_copy.store(0, Ordering::SeqCst);
                                fast_copy_menu_item.set_text("Fast Copy Snip (hotkey conflict)");
                                log::warn!("Fast-copy hotkey error: {err}");
                                warnings.push(format!("Fast-copy hotkey failed: {err}"));
                            }
                        }
                    }

                    match manager.register_secondary_from_str(cfg.quick_translate_hotkey.as_deref()) {
                        Ok(Some(hk)) => {
                            slots.quick_translate.store(hk.id(), Ordering::SeqCst);
                            log::info!(
                                "Registered quick-translate hotkey: {:?} (id={})",
                                cfg.quick_translate_hotkey,
                                hk.id()
                            );
                        }
                        Ok(None) => {
                            slots.quick_translate.store(0, Ordering::SeqCst);
                        }
                        Err(err) => {
                            slots.quick_translate.store(0, Ordering::SeqCst);
                            log::warn!("Quick-translate hotkey error: {err}");
                            warnings.push(format!("Quick-translate hotkey failed: {err}"));
                        }
                    }

                    match manager.register_quick_ask_from_str(cfg.quick_ask_hotkey.as_deref()) {
                        Ok(Some(hk)) => {
                            slots.quick_ask.store(hk.id(), Ordering::SeqCst);
                            let label = cfg.quick_ask_hotkey.as_deref().unwrap_or("");
                            quick_ask_menu_item.set_text(format!("Quick AI Ask ({label})"));
                            log::info!(
                                "Registered quick-ask hotkey: {:?} (id={})",
                                cfg.quick_ask_hotkey,
                                hk.id()
                            );
                        }
                        Ok(None) => {
                            slots.quick_ask.store(0, Ordering::SeqCst);
                            quick_ask_menu_item.set_text("Quick AI Ask");
                        }
                        Err(err) => {
                            slots.quick_ask.store(0, Ordering::SeqCst);
                            quick_ask_menu_item.set_text("Quick AI Ask (hotkey conflict)");
                            log::warn!("Quick-ask hotkey error: {err}");
                            warnings.push(format!("Quick-ask hotkey failed: {err}"));
                        }
                    }

                    if print_screen_active
                        && cfg
                            .record_hotkey
                            .as_deref()
                            .is_some_and(is_bare_print_screen_spec)
                    {
                        slots.record.store(0, Ordering::SeqCst);
                        *record_conflict_out = true;
                        record_menu_item.set_text(format_record_menu_label(
                            cfg.record_hotkey.as_deref(),
                            is_recording,
                            true,
                        ));
                        log::warn!(
                            "Record hotkey 'PrintScreen' conflicts with active Use PrintScreen Key hook"
                        );
                        warnings.push(
                            "Record hotkey failed: bare PrintScreen is reserved while Use PrintScreen Key is enabled."
                                .to_string(),
                        );
                    } else {
                        match manager.register_record_from_str(cfg.record_hotkey.as_deref()) {
                            Ok(Some(hk)) => {
                                slots.record.store(hk.id(), Ordering::SeqCst);
                                record_menu_item.set_text(format_record_menu_label(
                                    cfg.record_hotkey.as_deref(),
                                    is_recording,
                                    false,
                                ));
                                log::info!(
                                    "Registered record hotkey: {:?} (id={})",
                                    cfg.record_hotkey,
                                    hk.id()
                                );
                            }
                            Ok(None) => {
                                slots.record.store(0, Ordering::SeqCst);
                                record_menu_item.set_text(format_record_menu_label(
                                    None,
                                    is_recording,
                                    false,
                                ));
                            }
                            Err(err) => {
                                slots.record.store(0, Ordering::SeqCst);
                                *record_conflict_out = true;
                                record_menu_item.set_text(format_record_menu_label(
                                    cfg.record_hotkey.as_deref(),
                                    is_recording,
                                    true,
                                ));
                                log::warn!("Record hotkey error: {err}");
                                warnings.push(format!("Record hotkey failed: {err}"));
                            }
                        }
                    }
                }
                if is_recording {
                    let _ = tray_icon.set_tooltip(Some("Reticle — Recording..."));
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
                &record_item,
                &quick_ask_item,
                &slots,
                print_screen_hook.is_some(),
                recording_active,
                &mut record_hotkey_conflict,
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
            let fallback_slots = slots.clone();
            let mut shortcut_hook = match ShortcutFallbackHook::install(
                fallback_bindings(&latest_config, print_screen_hook.is_some(), &slots),
                move |event_id| {
                    let primary = fallback_slots.active.load(Ordering::SeqCst);
                    let fast_copy = fallback_slots.quick_copy.load(Ordering::SeqCst);
                    let quick = fallback_slots.quick_translate.load(Ordering::SeqCst);
                    let quick_ask = fallback_slots.quick_ask.load(Ordering::SeqCst);
                    let record = fallback_slots.record.load(Ordering::SeqCst);
                    let event = if primary != 0 && event_id == primary {
                        Some(UiEvent::TriggerSnip(SnipMode::Interactive))
                    } else if fast_copy != 0 && event_id == fast_copy {
                        Some(UiEvent::TriggerSnip(SnipMode::QuickCopy))
                    } else if quick != 0 && event_id == quick {
                        Some(UiEvent::TriggerSnip(SnipMode::QuickTranslate))
                    } else if quick_ask != 0 && event_id == quick_ask {
                        Some(UiEvent::TriggerQuickAsk)
                    } else if record != 0 && event_id == record {
                        Some(UiEvent::ToggleRecord)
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
                } else if event.id == record_menu_id {
                    Some(UiEvent::ToggleRecord)
                } else if event.id == quick_ask_id {
                    Some(UiEvent::TriggerQuickAsk)
                } else if event.id == close_pins_id {
                    Some(UiEvent::CloseAllPins)
                } else if event.id == open_snips_id {
                    Some(UiEvent::OpenScreenshotsFolder)
                } else if event.id == open_recs_id {
                    Some(UiEvent::OpenRecordingsFolder)
                } else if event.id == open_cfg_id {
                    Some(UiEvent::OpenConfigRequested(menu_cfg_path.clone()))
                } else if event.id == quit_id {
                    Some(UiEvent::Quit)
                } else {
                    None
                };
                if let Some(ev) = ui_ev {
                    let _ = menu_ui_tx.send(ev);
                    wake_ui(&menu_egui_slot);
                    // Note: Quit lets the UI finish async recording finalization before calling
                    // `tray_controller.request_shutdown()` (WM_SHUTDOWN_TRAY -> PostQuitMessage).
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
            let hk_slots = slots.clone();
            GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                if event.state == HotKeyState::Pressed {
                    if !mark_native_shortcut_delivery(event.id) {
                        log::debug!(
                            "Skipping duplicate native hotkey delivery (event_id={})",
                            event.id
                        );
                        return;
                    }
                    let primary = hk_slots.active.load(Ordering::SeqCst);
                    let fast_copy = hk_slots.quick_copy.load(Ordering::SeqCst);
                    let quick = hk_slots.quick_translate.load(Ordering::SeqCst);
                    let quick_ask = hk_slots.quick_ask.load(Ordering::SeqCst);
                    let record = hk_slots.record.load(Ordering::SeqCst);
                    log::info!(
                        "Global hotkey pressed (event_id={}, primary={}, fast_copy={}, quick={}, quick_ask={}, record={})",
                        event.id,
                        primary,
                        fast_copy,
                        quick,
                        quick_ask,
                        record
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
                    } else if record != 0 && event.id == record {
                        let _ = hk_ui_tx.send(UiEvent::ToggleRecord);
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
                                    let (updated, save_err) = match config::update_config_file(
                                        &config_path,
                                        &latest_config,
                                        |cfg| cfg.override_print_screen = desired,
                                    ) {
                                        Ok(cfg) => (cfg, None),
                                        Err(err) => {
                                            let mut fallback = latest_config.clone();
                                            fallback.override_print_screen = desired;
                                            (fallback, Some(err))
                                        }
                                    };
                                    latest_config = updated.clone();
                                    let prtsc_for_fast = updated
                                        .quick_copy_hotkey
                                        .as_deref()
                                        .is_some_and(is_bare_print_screen_spec);
                                    let prtsc_for_record = updated
                                        .record_hotkey
                                        .as_deref()
                                        .is_some_and(is_bare_print_screen_spec);
                                    if is_bare_print_screen_spec(&updated.hotkey)
                                        || prtsc_for_fast
                                        || prtsc_for_record
                                    {
                                        let _ = register_and_report(
                                            &mut hotkey_reg,
                                            &updated,
                                            &tray,
                                            &trigger_item,
                                            &fast_copy_item,
                                            &record_item,
                                            &quick_ask_item,
                                            &slots,
                                            print_screen_hook.is_some(),
                                            recording_active,
                                            &mut record_hotkey_conflict,
                                        );
                                    } else {
                                        update_tray_hotkey_labels(
                                            &tray,
                                            &trigger_item,
                                            &updated.hotkey,
                                            slots.active.load(Ordering::SeqCst) != 0,
                                            print_screen_hook.is_some(),
                                        );
                                    }
                                    if let Some(hook) = shortcut_hook.as_mut() {
                                        hook.update(fallback_bindings(
                                            &updated,
                                            print_screen_hook.is_some(),
                                            &slots,
                                        ));
                                    }
                                    let _ = ui_tx.send(UiEvent::ConfigUpdated {
                                        config: Box::new(updated),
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
                            let precheck = config::load_or_create_at(&config_path)
                                .unwrap_or_else(|_| latest_config.clone());
                            let Some(tunnel_info) = precheck
                                .ssh_tunnel
                                .as_ref()
                                .filter(|t| t.is_configured())
                                .map(|t| (t.host.clone(), t.local_port))
                            else {
                                ssh_tunnel_item.set_checked(false);
                                send_toast(&ui_tx, &egui_slot, "SSH Proxy Tunnel", "Add an \"ssh_tunnel\" entry in config.json first (Open config.json from the tray menu).", true);
                                continue;
                            };
                            let (host, local_port) = tunnel_info;
                            let (updated, save_err) = match config::update_config_file(
                                &config_path,
                                &latest_config,
                                |cfg| {
                                    if let Some(t) = cfg.ssh_tunnel.as_mut() {
                                        t.enabled = desired;
                                    }
                                },
                            ) {
                                Ok(cfg) => (cfg, None),
                                Err(err) => {
                                    let mut fallback = precheck;
                                    if let Some(t) = fallback.ssh_tunnel.as_mut() {
                                        t.enabled = desired;
                                    }
                                    (fallback, Some(err))
                                }
                            };
                            latest_config = updated.clone();
                            let _ = ui_tx.send(UiEvent::ConfigUpdated { config: Box::new(updated), toast: None });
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
                                    let (updated, save_err) = match config::update_config_file(
                                        &config_path,
                                        &latest_config,
                                        |cfg| cfg.auto_start = desired,
                                    ) {
                                        Ok(cfg) => (cfg, None),
                                        Err(err) => {
                                            let mut fallback = latest_config.clone();
                                            fallback.auto_start = desired;
                                            (fallback, Some(err))
                                        }
                                    };
                                    latest_config = updated.clone();
                                    let _ = ui_tx.send(UiEvent::ConfigUpdated { config: Box::new(updated), toast: None });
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
                                    let prev_cfg = latest_config.clone();
                                    let prev_prtsc_active = print_screen_hook.is_some();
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
                                        &record_item,
                                        &quick_ask_item,
                                        &slots,
                                        print_screen_hook.is_some(),
                                        recording_active,
                                        &mut record_hotkey_conflict,
                                    ) {
                                        warns.push(hk_warn);
                                        // If reload failed to register any primary shortcut while the
                                        // previous config had a working set, roll back hotkeys so the
                                        // user isn't left stranded without working shortcuts.
                                        if slots.active.load(Ordering::SeqCst) == 0
                                            && !(print_screen_hook.is_some()
                                                && is_bare_print_screen_spec(&new_cfg.hotkey))
                                        {
                                            let _ = sync_print_screen_hook(
                                                &mut print_screen_hook,
                                                prev_prtsc_active,
                                            );
                                            print_screen_item.set_checked(print_screen_hook.is_some());
                                            let _ = register_and_report(
                                                &mut hotkey_reg,
                                                &prev_cfg,
                                                &tray,
                                                &trigger_item,
                                                &fast_copy_item,
                                                &record_item,
                                                &quick_ask_item,
                                                &slots,
                                                print_screen_hook.is_some(),
                                                recording_active,
                                                &mut record_hotkey_conflict,
                                            );
                                            warns.push(
                                                "Kept previous working shortcuts until conflict is resolved."
                                                    .to_string(),
                                            );
                                        } else {
                                            latest_config = new_cfg.clone();
                                        }
                                    } else {
                                        latest_config = new_cfg.clone();
                                    }
                                    if let Some(hook) = shortcut_hook.as_mut() {
                                        hook.update(fallback_bindings(
                                            &latest_config,
                                            print_screen_hook.is_some(),
                                            &slots,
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
                                    let _ = ui_tx.send(UiEvent::ConfigUpdated { config: Box::new(new_cfg), toast });
                                    wake_ui(&egui_slot);
                                }
                                Err(err) => {
                                    log::warn!("Failed to reload config: {err}");
                                    send_toast(&ui_tx, &egui_slot, "Config Error", format!("Could not parse config.json: {err}"), true);
                                }
                            }
                            continue;
                        }
                        WM_SET_RECORDING_ACTIVE | WM_SET_RECORDING_IDLE => {
                            recording_active = msg.message == WM_SET_RECORDING_ACTIVE;
                            record_item.set_text(format_record_menu_label(
                                latest_config.record_hotkey.as_deref(),
                                recording_active,
                                record_hotkey_conflict,
                            ));
                            if recording_active {
                                let _ = tray.set_tooltip(Some("Reticle — Recording..."));
                            } else {
                                let prtsc_for_fast = latest_config
                                    .quick_copy_hotkey
                                    .as_deref()
                                    .is_some_and(is_bare_print_screen_spec);
                                update_tray_hotkey_labels(
                                    &tray,
                                    &trigger_item,
                                    &latest_config.hotkey,
                                    slots.active.load(Ordering::SeqCst) != 0,
                                    print_screen_hook.is_some() && !prtsc_for_fast,
                                );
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
