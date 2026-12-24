use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::GlobalHotKeyManager;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use thiserror::Error;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VK_CONTROL, VK_LWIN, VK_MENU,
    VK_RWIN, VK_SHIFT, VK_SNAPSHOT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_ALTDOWN, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum HotkeyError {
    #[error("hotkey string is empty")]
    Empty,
    #[error("invalid hotkey '{spec}': unknown token '{token}'")]
    UnknownToken { spec: String, token: String },
    #[error("invalid hotkey '{spec}': multiple primary keys specified")]
    MultipleKeys { spec: String },
    #[error("invalid hotkey '{spec}': missing primary key")]
    MissingKey { spec: String },
    #[error("failed to initialize global hotkey manager: {0}")]
    ManagerInit(String),
    #[error("hotkey '{spec}' is already in use or could not be registered ({reason})")]
    RegistrationFailed { spec: String, reason: String },
    #[error("failed to install PrintScreen keyboard hook: {0}")]
    PrintScreenHookFailed(String),
}

pub fn is_bare_print_screen_spec(spec: &str) -> bool {
    parse_hotkey(spec).is_ok_and(|hk| hk == HotKey::new(None, Code::PrintScreen))
}

pub fn parse_hotkey(spec: &str) -> Result<HotKey, HotkeyError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(HotkeyError::Empty);
    }

    let mut modifiers = Modifiers::empty();
    let mut key_code: Option<Code> = None;

    for raw_part in trimmed.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            return Err(HotkeyError::UnknownToken {
                spec: spec.to_string(),
                token: String::new(),
            });
        }
        let upper = part.to_ascii_uppercase();
        match upper.as_str() {
            "CTRL" | "CONTROL" => modifiers |= Modifiers::CONTROL,
            "SHIFT" => modifiers |= Modifiers::SHIFT,
            "ALT" => modifiers |= Modifiers::ALT,
            "SUPER" | "WIN" | "META" | "CMD" => modifiers |= Modifiers::META,
            other => {
                let code = parse_key_code(other).ok_or_else(|| HotkeyError::UnknownToken {
                    spec: spec.to_string(),
                    token: part.to_string(),
                })?;
                if key_code.is_some() {
                    return Err(HotkeyError::MultipleKeys {
                        spec: spec.to_string(),
                    });
                }
                key_code = Some(code);
            }
        }
    }

    let code = key_code.ok_or_else(|| HotkeyError::MissingKey {
        spec: spec.to_string(),
    })?;
    let mods = if modifiers.is_empty() {
        None
    } else {
        Some(modifiers)
    };
    Ok(HotKey::new(mods, code))
}

fn parse_key_code(token: &str) -> Option<Code> {
    match token {
        "A" => Some(Code::KeyA),
        "B" => Some(Code::KeyB),
        "C" => Some(Code::KeyC),
        "D" => Some(Code::KeyD),
        "E" => Some(Code::KeyE),
        "F" => Some(Code::KeyF),
        "G" => Some(Code::KeyG),
        "H" => Some(Code::KeyH),
        "I" => Some(Code::KeyI),
        "J" => Some(Code::KeyJ),
        "K" => Some(Code::KeyK),
        "L" => Some(Code::KeyL),
        "M" => Some(Code::KeyM),
        "N" => Some(Code::KeyN),
        "O" => Some(Code::KeyO),
        "P" => Some(Code::KeyP),
        "Q" => Some(Code::KeyQ),
        "R" => Some(Code::KeyR),
        "S" => Some(Code::KeyS),
        "T" => Some(Code::KeyT),
        "U" => Some(Code::KeyU),
        "V" => Some(Code::KeyV),
        "W" => Some(Code::KeyW),
        "X" => Some(Code::KeyX),
        "Y" => Some(Code::KeyY),
        "Z" => Some(Code::KeyZ),
        "0" | "DIGIT0" => Some(Code::Digit0),
        "1" | "DIGIT1" => Some(Code::Digit1),
        "2" | "DIGIT2" => Some(Code::Digit2),
        "3" | "DIGIT3" => Some(Code::Digit3),
        "4" | "DIGIT4" => Some(Code::Digit4),
        "5" | "DIGIT5" => Some(Code::Digit5),
        "6" | "DIGIT6" => Some(Code::Digit6),
        "7" | "DIGIT7" => Some(Code::Digit7),
        "8" | "DIGIT8" => Some(Code::Digit8),
        "9" | "DIGIT9" => Some(Code::Digit9),
        "F1" => Some(Code::F1),
        "F2" => Some(Code::F2),
        "F3" => Some(Code::F3),
        "F4" => Some(Code::F4),
        "F5" => Some(Code::F5),
        "F6" => Some(Code::F6),
        "F7" => Some(Code::F7),
        "F8" => Some(Code::F8),
        "F9" => Some(Code::F9),
        "F10" => Some(Code::F10),
        "F11" => Some(Code::F11),
        "F12" => Some(Code::F12),
        "SPACE" => Some(Code::Space),
        "TAB" => Some(Code::Tab),
        "ENTER" | "RETURN" => Some(Code::Enter),
        "BACKSPACE" => Some(Code::Backspace),
        "INSERT" => Some(Code::Insert),
        "DELETE" | "DEL" => Some(Code::Delete),
        "HOME" => Some(Code::Home),
        "END" => Some(Code::End),
        "PAGEUP" => Some(Code::PageUp),
        "PAGEDOWN" => Some(Code::PageDown),
        "PRINTSCREEN" | "PRTSC" => Some(Code::PrintScreen),
        _ => None,
    }
}

pub fn fallback_shortcut_from_spec(spec: &str, id: u32) -> Option<FallbackShortcut> {
    let mut modifiers = 0u32;
    let mut vk = None;
    for raw in spec.trim().split('+') {
        let part = raw.trim().to_ascii_uppercase();
        match part.as_str() {
            "CTRL" | "CONTROL" => modifiers |= MOD_CONTROL.0,
            "SHIFT" => modifiers |= MOD_SHIFT.0,
            "ALT" => modifiers |= MOD_ALT.0,
            "SUPER" | "WIN" | "META" | "CMD" => modifiers |= MOD_WIN.0,
            "SPACE" => vk = Some(0x20),
            "TAB" => vk = Some(0x09),
            "ENTER" | "RETURN" => vk = Some(0x0D),
            "PRINTSCREEN" | "PRTSC" => vk = Some(u32::from(VK_SNAPSHOT.0)),
            token if token.strip_prefix('F').is_some_and(|n| n.parse::<u32>().is_ok_and(|n| (1..=24).contains(&n))) => {
                vk = token.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()).map(|n| 0x70 + n - 1);
            }
            _ if part.len() == 1 && part.as_bytes()[0].is_ascii_uppercase() => {
                vk = Some(part.as_bytes()[0] as u32)
            }
            _ if part.len() == 1 && part.as_bytes()[0].is_ascii_digit() => {
                vk = Some(part.as_bytes()[0] as u32)
            }
            _ => return None,
        }
    }
    vk.map(|vk| FallbackShortcut { id, vk, modifiers })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeySlot {
    Primary,
    QuickCopy,
    Secondary,
    QuickAsk,
    Record,
}

pub struct HotkeyRegistration {
    manager: GlobalHotKeyManager,
    active: Option<HotKey>,
    quick_copy: Option<HotKey>,
    secondary: Option<HotKey>,
    quick_ask: Option<HotKey>,
    record: Option<HotKey>,
}

impl HotkeyRegistration {
    pub fn new() -> Result<Self, HotkeyError> {
        let manager =
            GlobalHotKeyManager::new().map_err(|e| HotkeyError::ManagerInit(e.to_string()))?;
        Ok(Self {
            manager,
            active: None,
            quick_copy: None,
            secondary: None,
            quick_ask: None,
            record: None,
        })
    }

    fn slot_mut(&mut self, slot: HotkeySlot) -> &mut Option<HotKey> {
        match slot {
            HotkeySlot::Primary => &mut self.active,
            HotkeySlot::QuickCopy => &mut self.quick_copy,
            HotkeySlot::Secondary => &mut self.secondary,
            HotkeySlot::QuickAsk => &mut self.quick_ask,
            HotkeySlot::Record => &mut self.record,
        }
    }

    fn clear_slot(&mut self, slot: HotkeySlot) {
        if let Some(prev) = self.slot_mut(slot).take() {
            let _ = self.manager.unregister(prev);
        }
    }

    fn check_conflict(&self, candidate: HotKey, exclude: HotkeySlot) -> Option<&'static str> {
        let slots = [
            (HotkeySlot::Primary, self.active, "matches the primary snip hotkey"),
            (HotkeySlot::QuickCopy, self.quick_copy, "matches the fast copy hotkey"),
            (HotkeySlot::Secondary, self.secondary, "matches the quick translate hotkey"),
            (HotkeySlot::QuickAsk, self.quick_ask, "matches the quick ask hotkey"),
            (HotkeySlot::Record, self.record, "matches the record hotkey"),
        ];
        for (slot, existing, reason) in slots {
            if slot != exclude && existing == Some(candidate) {
                return Some(reason);
            }
        }
        None
    }

    fn register_optional_slot(
        &mut self,
        slot: HotkeySlot,
        spec: Option<&str>,
    ) -> Result<Option<HotKey>, HotkeyError> {
        self.clear_slot(slot);
        let Some(raw) = spec.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let hotkey = parse_hotkey(raw)?;
        if let Some(reason) = self.check_conflict(hotkey, slot) {
            return Err(HotkeyError::RegistrationFailed {
                spec: raw.to_string(),
                reason: reason.to_string(),
            });
        }
        self.manager
            .register(hotkey)
            .map_err(|e| HotkeyError::RegistrationFailed {
                spec: raw.to_string(),
                reason: e.to_string(),
            })?;
        *self.slot_mut(slot) = Some(hotkey);
        Ok(Some(hotkey))
    }

    pub fn clear_primary(&mut self) {
        self.clear_slot(HotkeySlot::Primary);
    }

    pub fn clear_quick_copy(&mut self) {
        self.clear_slot(HotkeySlot::QuickCopy);
    }

    /// Unregisters all currently held hotkey slots so a full reload (including slot swaps like
    /// primary <-> record) validates cleanly against the new configuration rather than stale slots.
    pub fn clear_all(&mut self) {
        for slot in [
            HotkeySlot::Primary,
            HotkeySlot::QuickCopy,
            HotkeySlot::Secondary,
            HotkeySlot::QuickAsk,
            HotkeySlot::Record,
        ] {
            self.clear_slot(slot);
        }
    }

    pub fn register_from_str(&mut self, spec: &str) -> Result<HotKey, HotkeyError> {
        let hotkey = parse_hotkey(spec)?;
        if let Some(reason) = self.check_conflict(hotkey, HotkeySlot::Primary) {
            return Err(HotkeyError::RegistrationFailed {
                spec: spec.to_string(),
                reason: reason.to_string(),
            });
        }
        self.clear_slot(HotkeySlot::Primary);
        self.manager
            .register(hotkey)
            .map_err(|e| HotkeyError::RegistrationFailed {
                spec: spec.to_string(),
                reason: e.to_string(),
            })?;
        self.active = Some(hotkey);
        Ok(hotkey)
    }

    pub fn register_quick_copy_from_str(
        &mut self,
        spec: Option<&str>,
    ) -> Result<Option<HotKey>, HotkeyError> {
        self.register_optional_slot(HotkeySlot::QuickCopy, spec)
    }

    pub fn register_secondary_from_str(
        &mut self,
        spec: Option<&str>,
    ) -> Result<Option<HotKey>, HotkeyError> {
        self.register_optional_slot(HotkeySlot::Secondary, spec)
    }

    pub fn register_quick_ask_from_str(
        &mut self,
        spec: Option<&str>,
    ) -> Result<Option<HotKey>, HotkeyError> {
        self.register_optional_slot(HotkeySlot::QuickAsk, spec)
    }

    pub fn register_record_from_str(
        &mut self,
        spec: Option<&str>,
    ) -> Result<Option<HotKey>, HotkeyError> {
        self.register_optional_slot(HotkeySlot::Record, spec)
    }
}

impl Drop for HotkeyRegistration {
    fn drop(&mut self) {
        for slot in [
            HotkeySlot::Primary,
            HotkeySlot::QuickCopy,
            HotkeySlot::Secondary,
            HotkeySlot::QuickAsk,
            HotkeySlot::Record,
        ] {
            self.clear_slot(slot);
        }
    }
}

#[derive(Default)]
struct PrintScreenHookState {
    swallowed: bool,
    on_trigger: Option<Box<dyn Fn() + 'static>>,
}

thread_local! {
    static PRINT_SCREEN_STATE: RefCell<PrintScreenHookState> = RefCell::new(PrintScreenHookState::default());
}

const SHORTCUT_DEDUP_WINDOW: Duration = Duration::from_millis(120);

#[derive(Clone, Copy)]
pub struct FallbackShortcut {
    pub id: u32,
    pub vk: u32,
    pub modifiers: u32,
}

struct ShortcutHookState {
    bindings: Vec<FallbackShortcut>,
    held_vks: HashSet<u32>,
    on_trigger: Option<Box<dyn Fn(u32) + 'static>>,
}

thread_local! {
    static SHORTCUT_HOOK_STATE: RefCell<Option<ShortcutHookState>> = const { RefCell::new(None) };
}

static SHORTCUT_DELIVERY_LOG: OnceLock<Mutex<HashMap<u32, Instant>>> = OnceLock::new();

fn claim_shortcut_delivery_at(
    log: &mut HashMap<u32, Instant>,
    id: u32,
    now: Instant,
) -> bool {
    if log
        .get(&id)
        .is_some_and(|at| now.saturating_duration_since(*at) < SHORTCUT_DEDUP_WINDOW)
    {
        return false;
    }
    log.insert(id, now);
    true
}

fn claim_shortcut_delivery_nonblocking(id: u32) -> bool {
    let mutex = SHORTCUT_DELIVERY_LOG.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut log) = mutex.try_lock() else {
        return true;
    };
    claim_shortcut_delivery_at(&mut log, id, Instant::now())
}

fn fallback_modifier_match(required: u32, flags: u32) -> bool {
    let alt = (flags & LLKHF_ALTDOWN.0) != 0 || unsafe { GetAsyncKeyState(i32::from(VK_MENU.0)) < 0 };
    let ctrl = unsafe { GetAsyncKeyState(i32::from(VK_CONTROL.0)) < 0 };
    let shift = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0 };
    let win = unsafe {
        GetAsyncKeyState(i32::from(VK_LWIN.0)) < 0 || GetAsyncKeyState(i32::from(VK_RWIN.0)) < 0
    };
    (required & MOD_ALT.0 != 0) == alt
        && (required & MOD_CONTROL.0 != 0) == ctrl
        && (required & MOD_SHIFT.0 != 0) == shift
        && (required & MOD_WIN.0 != 0) == win
}

unsafe extern "system" fn shortcut_hook_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 {
        // SAFETY: WH_KEYBOARD_LL provides a KBDLLHOOKSTRUCT for HC_ACTION callbacks.
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        SHORTCUT_HOOK_STATE.with(|slot| {
            let Ok(mut guard) = slot.try_borrow_mut() else { return };
            let Some(state) = guard.as_mut() else { return };
            if matches!(msg, WM_KEYUP | WM_SYSKEYUP) {
                state.held_vks.remove(&kb.vkCode);
                return;
            }
            if !matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN) || !state.held_vks.insert(kb.vkCode) {
                return;
            }
            let ids: Vec<u32> = state
                .bindings
                .iter()
                .filter_map(|binding| {
                    (binding.vk == kb.vkCode && fallback_modifier_match(binding.modifiers, kb.flags.0))
                        .then_some(binding.id)
                })
                .collect();
            for id in ids {
                if !claim_shortcut_delivery_nonblocking(id) {
                    continue;
                }
                if let Some(callback) = state.on_trigger.as_ref() {
                    callback(id);
                }
            }
        });
    }
    // SAFETY: Preserve the system-wide low-level keyboard hook chain.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

pub struct ShortcutFallbackHook {
    handle: HHOOK,
    _not_send: PhantomData<*const ()>,
}

impl ShortcutFallbackHook {
    pub fn install<F>(bindings: Vec<FallbackShortcut>, on_trigger: F) -> Result<Self, HotkeyError>
    where
        F: Fn(u32) + 'static,
    {
        SHORTCUT_HOOK_STATE.with(|slot| {
            *slot.borrow_mut() = Some(ShortcutHookState {
                bindings,
                held_vks: HashSet::new(),
                on_trigger: Some(Box::new(on_trigger)),
            });
        });
        // SAFETY: Installs the hook on this tray thread, which pumps Win32 messages for its lifetime.
        let handle = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(shortcut_hook_proc), None, 0) }
            .map_err(|err| {
                SHORTCUT_HOOK_STATE.with(|slot| *slot.borrow_mut() = None);
                HotkeyError::PrintScreenHookFailed(err.to_string())
            })?;
        Ok(Self { handle, _not_send: PhantomData })
    }

    pub fn update(&mut self, bindings: Vec<FallbackShortcut>) {
        SHORTCUT_HOOK_STATE.with(|slot| {
            if let Some(state) = slot.borrow_mut().as_mut() {
                state.bindings = bindings;
                state.held_vks.clear();
            }
        });
    }
}

impl Drop for ShortcutFallbackHook {
    fn drop(&mut self) {
        // SAFETY: Unhooking the HHOOK installed by `install` on this thread.
        unsafe {
            let _ = UnhookWindowsHookEx(self.handle);
        }
        SHORTCUT_HOOK_STATE.with(|slot| *slot.borrow_mut() = None);
    }
}

/// Records a native `WM_HOTKEY` delivery and returns `false` if the same shortcut ID
/// was already delivered within `SHORTCUT_DEDUP_WINDOW` (e.g. by the low-level fallback hook).
pub fn mark_native_shortcut_delivery(id: u32) -> bool {
    let mutex = SHORTCUT_DELIVERY_LOG.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut log) = mutex.lock() else {
        return true;
    };
    claim_shortcut_delivery_at(&mut log, id, Instant::now())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrintScreenAction {
    PassThrough,
    SwallowAndTrigger,
    SwallowOnly,
}

fn classify_print_screen_event(
    vk_code: u32,
    msg: u32,
    modifiers_held: bool,
    already_swallowed: bool,
) -> (PrintScreenAction, bool) {
    if vk_code != u32::from(VK_SNAPSHOT.0) {
        return (PrintScreenAction::PassThrough, already_swallowed);
    }

    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if already_swallowed {
                (PrintScreenAction::SwallowOnly, true)
            } else if !modifiers_held {
                (PrintScreenAction::SwallowAndTrigger, true)
            } else {
                (PrintScreenAction::PassThrough, false)
            }
        }
        WM_KEYUP | WM_SYSKEYUP => {
            if already_swallowed {
                (PrintScreenAction::SwallowOnly, false)
            } else {
                (PrintScreenAction::PassThrough, false)
            }
        }
        _ => (PrintScreenAction::PassThrough, already_swallowed),
    }
}

fn any_modifier_held(flags: u32) -> bool {
    if (flags & LLKHF_ALTDOWN.0) != 0 {
        return true;
    }
    // SAFETY: Querying instantaneous modifier key state from Win32.
    unsafe {
        GetAsyncKeyState(i32::from(VK_CONTROL.0)) < 0
            || GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0
            || GetAsyncKeyState(i32::from(VK_MENU.0)) < 0
            || GetAsyncKeyState(i32::from(VK_LWIN.0)) < 0
            || GetAsyncKeyState(i32::from(VK_RWIN.0)) < 0
    }
}

unsafe extern "system" fn print_screen_hook_proc(
    n_code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if n_code == HC_ACTION as i32 && lparam.0 != 0 {
        // SAFETY: Win32 guarantees `lparam` points to a valid `KBDLLHOOKSTRUCT` when `n_code == HC_ACTION`.
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        let modifiers_held = any_modifier_held(kb.flags.0);

        let action = PRINT_SCREEN_STATE.with(|cell| {
            let Ok(mut state) = cell.try_borrow_mut() else {
                return PrintScreenAction::PassThrough;
            };
            let (action, next_swallowed) =
                classify_print_screen_event(kb.vkCode, msg, modifiers_held, state.swallowed);
            state.swallowed = next_swallowed;
            action
        });

        match action {
            PrintScreenAction::PassThrough => {}
            PrintScreenAction::SwallowAndTrigger => {
                PRINT_SCREEN_STATE.with(|cell| {
                    if let Ok(state) = cell.try_borrow()
                        && let Some(ref on_trigger) = state.on_trigger
                    {
                        on_trigger();
                    }
                });
                return LRESULT(1);
            }
            PrintScreenAction::SwallowOnly => {
                return LRESULT(1);
            }
        }
    }

    // SAFETY: Forwarding unhandled hook events down the Win32 hook chain.
    unsafe { CallNextHookEx(None, n_code, wparam, lparam) }
}

/// Thread-affine `WH_KEYBOARD_LL` hook that intercepts bare `PrintScreen` (`VK_SNAPSHOT`)
/// before Windows Snipping Tool sees it. Must be installed and dropped on a thread running
/// a Win32 message loop (`GetMessageW` / `PeekMessageW`).
pub struct PrintScreenHook {
    handle: HHOOK,
    _not_send: PhantomData<*const ()>,
}

impl PrintScreenHook {
    pub fn install<F>(on_trigger: F) -> Result<Self, HotkeyError>
    where
        F: Fn() + 'static,
    {
        PRINT_SCREEN_STATE.with(|cell| {
            let mut state = cell.borrow_mut();
            state.swallowed = false;
            state.on_trigger = Some(Box::new(on_trigger));
        });

        // SAFETY: `print_screen_hook_proc` is a valid low-level keyboard hook callback,
        // and this thread pumps Win32 messages via `GetMessageW`.
        let handle = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(print_screen_hook_proc), None, 0) }
            .map_err(|err| {
                PRINT_SCREEN_STATE.with(|cell| {
                    let mut state = cell.borrow_mut();
                    state.swallowed = false;
                    state.on_trigger = None;
                });
                HotkeyError::PrintScreenHookFailed(err.to_string())
            })?;

        Ok(Self {
            handle,
            _not_send: PhantomData,
        })
    }
}

impl Drop for PrintScreenHook {
    fn drop(&mut self) {
        // SAFETY: Unhooking the `HHOOK` previously installed by `PrintScreenHook::install`.
        unsafe {
            let _ = UnhookWindowsHookEx(self.handle);
        }
        PRINT_SCREEN_STATE.with(|cell| {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.swallowed = false;
                state.on_trigger = None;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_hotkey() {
        let hk = parse_hotkey("Ctrl+Shift+O").expect("parse Ctrl+Shift+O");
        assert_eq!(
            hk,
            HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyO)
        );
        let ask = parse_hotkey(crate::config::DEFAULT_QUICK_ASK_HOTKEY).expect("parse Alt+A");
        assert_eq!(ask, HotKey::new(Some(Modifiers::ALT), Code::KeyA));
    }

    #[test]
    fn parses_case_insensitive_with_spaces() {
        let hk = parse_hotkey("  ctrl + o ").expect("parse ctrl + o");
        assert_eq!(hk, HotKey::new(Some(Modifiers::CONTROL), Code::KeyO));

        let hk2 = parse_hotkey("Alt+Win+F9").expect("parse Alt+Win+F9");
        assert_eq!(
            hk2,
            HotKey::new(Some(Modifiers::ALT | Modifiers::META), Code::F9)
        );
    }

    #[test]
    fn rejects_invalid_hotkey_strings() {
        assert_eq!(parse_hotkey(""), Err(HotkeyError::Empty));
        assert!(matches!(
            parse_hotkey("Ctrl+Shift"),
            Err(HotkeyError::MissingKey { .. })
        ));
        assert!(matches!(
            parse_hotkey("Ctrl+A+B"),
            Err(HotkeyError::MultipleKeys { .. })
        ));
        assert!(matches!(
            parse_hotkey("Ctrl+NotAKey"),
            Err(HotkeyError::UnknownToken { .. })
        ));
    }

    #[test]
    fn detects_bare_print_screen_spec() {
        assert!(is_bare_print_screen_spec("PrintScreen"));
        assert!(is_bare_print_screen_spec(" prtsc "));
        assert!(!is_bare_print_screen_spec("Alt+PrintScreen"));
        assert!(!is_bare_print_screen_spec("Ctrl+Shift+O"));
    }

    #[test]
    fn print_screen_classifier_swallows_bare_press_repeat_and_release() {
        let prtsc = u32::from(VK_SNAPSHOT.0);

        // Initial bare press triggers and swallows.
        assert_eq!(
            classify_print_screen_event(prtsc, WM_KEYDOWN, false, false),
            (PrintScreenAction::SwallowAndTrigger, true)
        );
        // Auto-repeat while held swallows without re-triggering.
        assert_eq!(
            classify_print_screen_event(prtsc, WM_KEYDOWN, false, true),
            (PrintScreenAction::SwallowOnly, true)
        );
        // Matching release swallows so Windows Snipping Tool does not fire on key-up.
        assert_eq!(
            classify_print_screen_event(prtsc, WM_KEYUP, false, true),
            (PrintScreenAction::SwallowOnly, false)
        );
        // Straggling key-up when not swallowed passes through.
        assert_eq!(
            classify_print_screen_event(prtsc, WM_KEYUP, false, false),
            (PrintScreenAction::PassThrough, false)
        );
    }

    #[test]
    fn print_screen_classifier_preserves_modifier_combos_and_other_keys() {
        let prtsc = u32::from(VK_SNAPSHOT.0);

        // Alt+PrtSc / Win+PrtSc passes through both down and up.
        assert_eq!(
            classify_print_screen_event(prtsc, WM_SYSKEYDOWN, true, false),
            (PrintScreenAction::PassThrough, false)
        );
        assert_eq!(
            classify_print_screen_event(prtsc, WM_SYSKEYUP, false, false),
            (PrintScreenAction::PassThrough, false)
        );

        // Unrelated keys never alter swallowed state.
        assert_eq!(
            classify_print_screen_event(0x41, WM_KEYDOWN, false, true),
            (PrintScreenAction::PassThrough, true)
        );
    }

    #[test]
    fn installs_and_drops_print_screen_hook() {
        let hook = PrintScreenHook::install(|| {}).expect("install WH_KEYBOARD_LL hook");
        drop(hook);
    }

    #[test]
    fn shortcut_delivery_deduplicates_both_native_and_fallback_races() {
        let mut log = HashMap::new();
        let t0 = Instant::now();
        assert!(claim_shortcut_delivery_at(&mut log, 42, t0));
        assert!(
            !claim_shortcut_delivery_at(&mut log, 42, t0 + Duration::from_millis(20)),
            "second delivery inside dedup window must be suppressed"
        );
        assert!(
            claim_shortcut_delivery_at(&mut log, 99, t0 + Duration::from_millis(20)),
            "different shortcut IDs must not interfere"
        );
        assert!(
            claim_shortcut_delivery_at(&mut log, 42, t0 + SHORTCUT_DEDUP_WINDOW),
            "subsequent press after dedup window must fire"
        );
    }

    #[test]
    fn parses_record_hotkey_and_fallback_shortcut() {
        let hk = parse_hotkey("Alt+Shift+R").expect("parse Alt+Shift+R");
        assert_eq!(
            hk,
            HotKey::new(Some(Modifiers::ALT | Modifiers::SHIFT), Code::KeyR)
        );
        assert_eq!(
            parse_hotkey(crate::config::DEFAULT_RECORD_HOTKEY).expect("parse default record hotkey"),
            hk
        );

        let fb = fallback_shortcut_from_spec("Alt+Shift+R", 99)
            .expect("parse Alt+Shift+R fallback shortcut");
        assert_eq!(fb.id, 99);
        assert_eq!(fb.vk, u32::from(b'R'));
        assert_eq!(fb.modifiers, MOD_ALT.0 | MOD_SHIFT.0);
    }
}
