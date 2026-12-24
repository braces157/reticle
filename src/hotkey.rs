use global_hotkey::GlobalHotKeyManager;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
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
    CallNextHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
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
    parse_shortcut(spec).map(|shortcut| shortcut.hotkey)
}

pub fn fallback_shortcut_from_spec(spec: &str, id: u32) -> Option<FallbackShortcut> {
    let shortcut = parse_shortcut(spec).ok()?;
    Some(FallbackShortcut {
        id,
        vk: shortcut.vk,
        modifiers: shortcut.modifiers,
    })
}

struct ParsedShortcut {
    hotkey: HotKey,
    vk: u32,
    modifiers: u32,
}

fn parse_shortcut(spec: &str) -> Result<ParsedShortcut, HotkeyError> {
    if spec.trim().is_empty() {
        return Err(HotkeyError::Empty);
    }

    let mut mods = Modifiers::empty();
    let mut modifiers = 0;
    let mut key = None;
    for part in spec.split('+').map(str::trim) {
        let (modifier, flag) = match part.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => (Modifiers::CONTROL, MOD_CONTROL),
            "SHIFT" => (Modifiers::SHIFT, MOD_SHIFT),
            "ALT" => (Modifiers::ALT, MOD_ALT),
            "SUPER" | "WIN" | "META" | "CMD" => (Modifiers::META, MOD_WIN),
            token => {
                let parsed = parse_key_token(token).ok_or_else(|| HotkeyError::UnknownToken {
                    spec: spec.to_string(),
                    token: part.to_string(),
                })?;
                if key.replace(parsed).is_some() {
                    return Err(HotkeyError::MultipleKeys {
                        spec: spec.to_string(),
                    });
                }
                continue;
            }
        };
        mods |= modifier;
        modifiers |= flag.0;
    }
    let (code, vk) = key.ok_or_else(|| HotkeyError::MissingKey {
        spec: spec.to_string(),
    })?;
    Ok(ParsedShortcut {
        hotkey: HotKey::new((!mods.is_empty()).then_some(mods), code),
        vk,
        modifiers,
    })
}

fn parse_key_token(token: &str) -> Option<(Code, u32)> {
    use Code::*;
    const LETTERS: [Code; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    const DIGITS: [Code; 10] = [
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ];
    const FUNCTIONS: [Code; 24] = [
        F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20,
        F21, F22, F23, F24,
    ];

    if let [letter @ b'A'..=b'Z'] = *token.as_bytes() {
        return Some((LETTERS[(letter - b'A') as usize], u32::from(letter)));
    }
    if let [digit @ b'0'..=b'9'] = *token.strip_prefix("DIGIT").unwrap_or(token).as_bytes() {
        return Some((DIGITS[(digit - b'0') as usize], u32::from(digit)));
    }
    if let Some(number) = token.strip_prefix('F') {
        let index = number.parse::<u32>().ok()?.checked_sub(1)?;
        return Some((*FUNCTIONS.get(index as usize)?, 0x70 + index));
    }
    Some(match token {
        "SPACE" => (Space, 0x20),
        "TAB" => (Tab, 0x09),
        "ENTER" | "RETURN" => (Enter, 0x0D),
        "BACKSPACE" => (Backspace, 0x08),
        "INSERT" => (Insert, 0x2D),
        "DELETE" | "DEL" => (Delete, 0x2E),
        "HOME" => (Home, 0x24),
        "END" => (End, 0x23),
        "PAGEUP" => (PageUp, 0x21),
        "PAGEDOWN" => (PageDown, 0x22),
        "PRINTSCREEN" | "PRTSC" => (PrintScreen, u32::from(VK_SNAPSHOT.0)),
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HotkeySlot {
    Primary = 0,
    QuickCopy = 1,
    QuickTranslate = 2,
    QuickAsk = 3,
    Record = 4,
}

impl HotkeySlot {
    const ALL: [Self; 5] = [
        Self::Primary,
        Self::QuickCopy,
        Self::QuickTranslate,
        Self::QuickAsk,
        Self::Record,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Primary => "primary snip",
            Self::QuickCopy => "fast copy",
            Self::QuickTranslate => "quick translate",
            Self::QuickAsk => "quick ask",
            Self::Record => "record",
        }
    }
}

pub struct HotkeyRegistration {
    manager: GlobalHotKeyManager,
    slots: [Option<HotKey>; 5],
}

impl HotkeyRegistration {
    pub fn new() -> Result<Self, HotkeyError> {
        let manager =
            GlobalHotKeyManager::new().map_err(|e| HotkeyError::ManagerInit(e.to_string()))?;
        Ok(Self {
            manager,
            slots: [None; 5],
        })
    }

    fn clear_slot(&mut self, slot: HotkeySlot) {
        if let Some(prev) = self.slots[slot as usize].take() {
            let _ = self.manager.unregister(prev);
        }
    }

    pub fn clear_all(&mut self) {
        for slot in HotkeySlot::ALL {
            self.clear_slot(slot);
        }
    }

    fn register_slot(
        &mut self,
        slot: HotkeySlot,
        spec: Option<&str>,
    ) -> Result<Option<HotKey>, HotkeyError> {
        self.clear_slot(slot);
        let (raw, hotkey) = if slot == HotkeySlot::Primary {
            let raw = spec.unwrap_or_default();
            (raw, parse_hotkey(raw)?)
        } else {
            let Some(raw) = spec.map(str::trim).filter(|s| !s.is_empty()) else {
                return Ok(None);
            };
            (raw, parse_hotkey(raw)?)
        };
        let failed = |reason| HotkeyError::RegistrationFailed {
            spec: raw.to_string(),
            reason,
        };
        for other in HotkeySlot::ALL {
            if self.slots[other as usize] == Some(hotkey) {
                return Err(failed(format!("matches the {} hotkey", other.label())));
            }
        }
        self.manager
            .register(hotkey)
            .map_err(|e| failed(e.to_string()))?;
        self.slots[slot as usize] = Some(hotkey);
        Ok(Some(hotkey))
    }

    pub fn clear_primary(&mut self) {
        self.clear_slot(HotkeySlot::Primary);
    }

    pub fn clear_quick_copy(&mut self) {
        self.clear_slot(HotkeySlot::QuickCopy);
    }

    pub fn register_from_str(&mut self, spec: &str) -> Result<HotKey, HotkeyError> {
        self.register_slot(HotkeySlot::Primary, Some(spec))?
            .ok_or(HotkeyError::Empty)
    }

    pub fn register_quick_copy_from_str(
        &mut self,
        spec: Option<&str>,
    ) -> Result<Option<HotKey>, HotkeyError> {
        self.register_slot(HotkeySlot::QuickCopy, spec)
    }

    pub fn register_secondary_from_str(
        &mut self,
        spec: Option<&str>,
    ) -> Result<Option<HotKey>, HotkeyError> {
        self.register_slot(HotkeySlot::QuickTranslate, spec)
    }

    pub fn register_quick_ask_from_str(
        &mut self,
        spec: Option<&str>,
    ) -> Result<Option<HotKey>, HotkeyError> {
        self.register_slot(HotkeySlot::QuickAsk, spec)
    }

    pub fn register_record_from_str(
        &mut self,
        spec: Option<&str>,
    ) -> Result<Option<HotKey>, HotkeyError> {
        self.register_slot(HotkeySlot::Record, spec)
    }
}

impl Drop for HotkeyRegistration {
    fn drop(&mut self) {
        self.clear_all();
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

fn claim_shortcut_delivery_at(log: &mut HashMap<u32, Instant>, id: u32, now: Instant) -> bool {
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
    let alt =
        (flags & LLKHF_ALTDOWN.0) != 0 || unsafe { GetAsyncKeyState(i32::from(VK_MENU.0)) < 0 };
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

unsafe extern "system" fn shortcut_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 {
        // SAFETY: WH_KEYBOARD_LL provides a KBDLLHOOKSTRUCT for HC_ACTION callbacks.
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        SHORTCUT_HOOK_STATE.with(|slot| {
            let Ok(mut guard) = slot.try_borrow_mut() else {
                return;
            };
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
                    (binding.vk == kb.vkCode
                        && fallback_modifier_match(binding.modifiers, kb.flags.0))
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
        let handle =
            unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(shortcut_hook_proc), None, 0) }
                .map_err(|err| {
                    SHORTCUT_HOOK_STATE.with(|slot| *slot.borrow_mut() = None);
                    HotkeyError::PrintScreenHookFailed(err.to_string())
                })?;
        Ok(Self {
            handle,
            _not_send: PhantomData,
        })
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
        let handle =
            unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(print_screen_hook_proc), None, 0) }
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
    fn fallback_and_native_share_keys_and_modifiers() {
        for (token, code, vk) in [
            ("DIGIT0", Code::Digit0, 0x30),
            ("DELETE", Code::Delete, 0x2E),
            ("HOME", Code::Home, 0x24),
            ("F12", Code::F12, 0x7B),
            ("PRTSC", Code::PrintScreen, 0x2C),
            ("F24", Code::F24, 0x87),
            ("Z", Code::KeyZ, 0x5A),
            ("pagedown", Code::PageDown, 0x22),
        ] {
            let spec = format!("control + Win + {token}");
            assert_eq!(
                parse_hotkey(&spec).unwrap(),
                HotKey::new(Some(Modifiers::CONTROL | Modifiers::META), code)
            );
            let fallback = fallback_shortcut_from_spec(&spec, 12).unwrap();
            assert_eq!(
                (fallback.id, fallback.vk, fallback.modifiers),
                (12, vk, MOD_CONTROL.0 | MOD_WIN.0)
            );
        }
        for invalid in ["A+B", "CTRL", "F0", "F25", "DIGITA"] {
            assert!(parse_hotkey(invalid).is_err());
            assert!(fallback_shortcut_from_spec(invalid, 1).is_none());
        }
    }

    #[test]
    fn reports_conflicts_between_all_slots() {
        let mut reg = HotkeyRegistration::new().unwrap();
        let a = parse_hotkey("Ctrl+A").unwrap();
        for occupied in HotkeySlot::ALL {
            reg.slots[occupied as usize] = Some(a);
            for target in HotkeySlot::ALL {
                if occupied != target {
                    assert_eq!(
                        reg.register_slot(target, Some("Control+a")),
                        Err(HotkeyError::RegistrationFailed {
                            spec: "Control+a".into(),
                            reason: format!("matches the {} hotkey", occupied.label()),
                        })
                    );
                }
            }
            reg.slots[occupied as usize] = None;
        }
        reg.slots[HotkeySlot::Primary as usize] = Some(a);
        assert!(reg.register_from_str("not-a-valid-key").is_err());
        assert!(
            reg.slots[HotkeySlot::Primary as usize].is_none(),
            "invalid primary spec must clear the previous primary slot"
        );
        reg.slots[HotkeySlot::Primary as usize] = Some(a);
        reg.slots[HotkeySlot::QuickCopy as usize] = Some(parse_hotkey("Ctrl+B").unwrap());
        reg.clear_all();
        assert!(reg.slots.iter().all(Option::is_none));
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

        assert_eq!(
            classify_print_screen_event(prtsc, WM_KEYDOWN, false, false),
            (PrintScreenAction::SwallowAndTrigger, true)
        );
        assert_eq!(
            classify_print_screen_event(prtsc, WM_KEYDOWN, false, true),
            (PrintScreenAction::SwallowOnly, true)
        );
        assert_eq!(
            classify_print_screen_event(prtsc, WM_KEYUP, false, true),
            (PrintScreenAction::SwallowOnly, false)
        );
        assert_eq!(
            classify_print_screen_event(prtsc, WM_KEYUP, false, false),
            (PrintScreenAction::PassThrough, false)
        );
    }

    #[test]
    fn print_screen_classifier_preserves_modifier_combos_and_other_keys() {
        let prtsc = u32::from(VK_SNAPSHOT.0);

        assert_eq!(
            classify_print_screen_event(prtsc, WM_SYSKEYDOWN, true, false),
            (PrintScreenAction::PassThrough, false)
        );
        assert_eq!(
            classify_print_screen_event(prtsc, WM_SYSKEYUP, false, false),
            (PrintScreenAction::PassThrough, false)
        );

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
            parse_hotkey(crate::config::DEFAULT_RECORD_HOTKEY)
                .expect("parse default record hotkey"),
            hk
        );

        let fb = fallback_shortcut_from_spec("Alt+Shift+R", 99)
            .expect("parse Alt+Shift+R fallback shortcut");
        assert_eq!(fb.id, 99);
        assert_eq!(fb.vk, u32::from(b'R'));
        assert_eq!(fb.modifiers, MOD_ALT.0 | MOD_SHIFT.0);
    }
}
