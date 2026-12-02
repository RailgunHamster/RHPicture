#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
#[cfg(windows)]
use windows::Win32::System::Threading::GetCurrentThreadId;
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    RegisterHotKey, UnregisterHotKey, VK_CONTROL, VK_LCONTROL, VK_LWIN, VK_MENU, VK_RCONTROL,
    VK_RWIN, VK_SHIFT,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE, PeekMessageW,
    PostMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

pub const HOTKEY_ID_SCREENSHOT: i32 = 1001;
pub const HOTKEY_ID_PIN_CLIPBOARD: i32 = 1002;
pub const HOTKEY_ID_TOGGLE_PINS: i32 = 1003;
pub const HOTKEY_ID_SCREENSHOT_COPY: i32 = 1004;
pub const HOTKEY_ID_SCREENSHOT_PIN: i32 = 1005;
pub const HOTKEY_ID_SCREENSHOT_SAVE: i32 = 1006;
pub const HOTKEY_ID_DELAY_SCREENSHOT: i32 = 1007;

pub const MOD_FLAG_ALT: u32 = 0x0001;
pub const MOD_FLAG_CTRL: u32 = 0x0002;
pub const MOD_FLAG_SHIFT: u32 = 0x0004;
pub const MOD_FLAG_WIN: u32 = 0x0008;
pub const MOD_FLAG_LCTRL: u32 = 0x0010;
pub const MOD_FLAG_RCTRL: u32 = 0x0020;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModifierState {
    pub lctrl: bool,
    pub rctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotkeySpec {
    pub modifiers: u32,
    pub vk: u32,
}

impl HotkeySpec {
    pub fn parse(input: &str) -> Result<Option<Self>, String> {
        let trimmed = input.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") || trimmed == "无" {
            return Ok(None);
        }

        let mut modifiers = 0u32;
        let mut key_token: Option<&str> = None;

        for raw in trimmed.split('+') {
            let part = raw.trim();
            if part.is_empty() {
                return Err(format!("无效的快捷键格式：{input}"));
            }
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => modifiers |= MOD_FLAG_CTRL,
                "lctrl" | "lcontrol" | "leftctrl" | "leftcontrol" => modifiers |= MOD_FLAG_LCTRL,
                "rctrl" | "rcontrol" | "rightctrl" | "rightcontrol" => modifiers |= MOD_FLAG_RCTRL,
                "alt" => modifiers |= MOD_FLAG_ALT,
                "shift" => modifiers |= MOD_FLAG_SHIFT,
                "win" | "super" | "meta" => modifiers |= MOD_FLAG_WIN,
                _ => {
                    if key_token.is_some() {
                        return Err(format!("快捷键只能包含一个主键：{input}"));
                    }
                    key_token = Some(part);
                }
            }
        }

        if (modifiers & (MOD_FLAG_LCTRL | MOD_FLAG_RCTRL)) != 0 {
            modifiers &= !MOD_FLAG_CTRL;
        }

        let key = key_token.ok_or_else(|| format!("快捷键缺少主键：{input}"))?;
        let vk = key_name_to_vk(key).ok_or_else(|| format!("不支持的按键：{key}"))?;

        Ok(Some(Self { modifiers, vk }))
    }

    pub fn format(self) -> String {
        let mut parts = Vec::new();
        if self.modifiers & MOD_FLAG_CTRL != 0 {
            parts.push("Ctrl");
        }
        if self.modifiers & MOD_FLAG_LCTRL != 0 {
            parts.push("LCtrl");
        }
        if self.modifiers & MOD_FLAG_RCTRL != 0 {
            parts.push("RCtrl");
        }
        if self.modifiers & MOD_FLAG_ALT != 0 {
            parts.push("Alt");
        }
        if self.modifiers & MOD_FLAG_SHIFT != 0 {
            parts.push("Shift");
        }
        if self.modifiers & MOD_FLAG_WIN != 0 {
            parts.push("Win");
        }
        let key = vk_to_key_name(self.vk).unwrap_or_else(|| format!("VK_{:02X}", self.vk));
        let mut out = parts.join("+");
        if !out.is_empty() {
            out.push('+');
        }
        out.push_str(&key);
        out
    }

    pub fn requires_hook(self) -> bool {
        (self.modifiers & (MOD_FLAG_LCTRL | MOD_FLAG_RCTRL)) != 0
    }

    pub fn matches_state(self, vk: u32, state: ModifierState) -> bool {
        if self.vk != vk {
            return false;
        }
        let want_alt = (self.modifiers & MOD_FLAG_ALT) != 0;
        let want_shift = (self.modifiers & MOD_FLAG_SHIFT) != 0;
        let want_win = (self.modifiers & MOD_FLAG_WIN) != 0;
        if state.alt != want_alt || state.shift != want_shift || state.win != want_win {
            return false;
        }

        let want_lctrl = (self.modifiers & MOD_FLAG_LCTRL) != 0;
        let want_rctrl = (self.modifiers & MOD_FLAG_RCTRL) != 0;
        let want_any_ctrl = (self.modifiers & MOD_FLAG_CTRL) != 0;
        if want_lctrl || want_rctrl {
            state.lctrl == want_lctrl && state.rctrl == want_rctrl
        } else if want_any_ctrl {
            state.lctrl || state.rctrl
        } else {
            !state.lctrl && !state.rctrl
        }
    }

    pub fn is_modifier_only_vk(vk: u32) -> bool {
        matches!(
            vk,
            0x10 | 0x11 | 0x12 | 0xA0..=0xA5 | 0x5B | 0x5C
        )
    }
}

pub fn key_name_to_vk(name: &str) -> Option<u32> {
    let upper = name.trim().to_ascii_uppercase();
    if upper.len() == 1 {
        let b = upper.as_bytes()[0];
        if b.is_ascii_uppercase() || b.is_ascii_digit() {
            return Some(b as u32);
        }
        return match b {
            b'-' => Some(0xBD),
            b'=' => Some(0xBB),
            b'[' => Some(0xDB),
            b']' => Some(0xDD),
            b';' => Some(0xBA),
            b'\'' => Some(0xDE),
            b',' => Some(0xBC),
            b'.' => Some(0xBE),
            b'/' => Some(0xBF),
            b'`' => Some(0xC0),
            b'\\' => Some(0xDC),
            _ => None,
        };
    }

    if let Some(num) = upper.strip_prefix('F') {
        if let Ok(n) = num.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x70 + (n - 1));
            }
        }
    }
    if let Some(num) = upper.strip_prefix("NUMPAD") {
        if let Ok(n) = num.parse::<u32>() {
            if n <= 9 {
                return Some(0x60 + n);
            }
        }
    }

    match upper.as_str() {
        "PRINTSCREEN" | "PRTSC" | "SNAPSHOT" => Some(0x2C),
        "INSERT" | "INS" => Some(0x2D),
        "DELETE" | "DEL" => Some(0x2E),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PAGEUP" | "PGUP" => Some(0x21),
        "PAGEDOWN" | "PGDN" => Some(0x22),
        "SPACE" => Some(0x20),
        "TAB" => Some(0x09),
        "ENTER" | "RETURN" => Some(0x0D),
        "BACKSPACE" | "BS" => Some(0x08),
        "PAUSE" => Some(0x13),
        "UP" => Some(0x26),
        "DOWN" => Some(0x28),
        "LEFT" => Some(0x25),
        "RIGHT" => Some(0x27),
        _ => None,
    }
}

pub fn vk_to_key_name(vk: u32) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some((vk as u8 as char).to_string()),
        0x70..=0x87 => Some(format!("F{}", vk - 0x70 + 1)),
        0x60..=0x69 => Some(format!("Numpad{}", vk - 0x60)),
        0x2C => Some("PrintScreen".into()),
        0x2D => Some("Insert".into()),
        0x2E => Some("Delete".into()),
        0x24 => Some("Home".into()),
        0x23 => Some("End".into()),
        0x21 => Some("PageUp".into()),
        0x22 => Some("PageDown".into()),
        0x20 => Some("Space".into()),
        0x09 => Some("Tab".into()),
        0x0D => Some("Enter".into()),
        0x08 => Some("Backspace".into()),
        0x13 => Some("Pause".into()),
        0x26 => Some("Up".into()),
        0x28 => Some("Down".into()),
        0x25 => Some("Left".into()),
        0x27 => Some("Right".into()),
        0xBD => Some("-".into()),
        0xBB => Some("=".into()),
        0xDB => Some("[".into()),
        0xDD => Some("]".into()),
        0xBA => Some(";".into()),
        0xDE => Some("'".into()),
        0xBC => Some(",".into()),
        0xBE => Some(".".into()),
        0xBF => Some("/".into()),
        0xC0 => Some("`".into()),
        0xDC => Some("\\".into()),
        _ => None,
    }
}

#[cfg(windows)]
mod hook_manager {
    use super::*;
    use std::cell::RefCell;
    use std::sync::{Mutex, OnceLock, mpsc};
    use std::thread::{self, JoinHandle};

    struct HookState {
        target_hwnd: isize,
        bindings: Vec<(i32, HotkeySpec)>,
        suppressed_vks: [u64; 4],
    }

    impl HookState {
        fn is_suppressed(&self, vk: u32) -> bool {
            let idx = (vk >> 6) as usize;
            idx < self.suppressed_vks.len() && (self.suppressed_vks[idx] & (1u64 << (vk & 63))) != 0
        }

        fn set_suppressed(&mut self, vk: u32, down: bool) {
            let idx = (vk >> 6) as usize;
            if idx >= self.suppressed_vks.len() {
                return;
            }
            let bit = 1u64 << (vk & 63);
            if down {
                self.suppressed_vks[idx] |= bit;
            } else {
                self.suppressed_vks[idx] &= !bit;
            }
        }
    }

    struct HookRunner {
        thread_id: u32,
        handle: JoinHandle<()>,
    }

    static HOOK_RUNNER: OnceLock<Mutex<Option<HookRunner>>> = OnceLock::new();

    thread_local! {
        static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
    }

    fn key_down_async(vk: u16) -> bool {
        unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
    }

    unsafe extern "system" fn ll_keyboard_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code < 0 {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let vk = kb.vkCode;
        let msg = wparam.0 as u32;

        if msg == WM_KEYUP || msg == WM_SYSKEYUP {
            HOOK_STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if vk == VK_LCONTROL.0 as u32
                        || vk == VK_RCONTROL.0 as u32
                        || vk == VK_CONTROL.0 as u32
                    {
                        state.suppressed_vks = [0; 4];
                    } else {
                        state.set_suppressed(vk, false);
                    }
                }
            });
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }

        if (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN) && !HotkeySpec::is_modifier_only_vk(vk) {
            let mods = ModifierState {
                lctrl: key_down_async(VK_LCONTROL.0),
                rctrl: key_down_async(VK_RCONTROL.0),
                alt: key_down_async(VK_MENU.0),
                shift: key_down_async(VK_SHIFT.0),
                win: key_down_async(VK_LWIN.0) || key_down_async(VK_RWIN.0),
            };
            let swallow = HOOK_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(state) = borrow.as_mut() else {
                    return false;
                };
                let Some(&(id, _)) = state.bindings.iter().find(|(_, spec)| spec.matches_state(vk, mods)) else {
                    return false;
                };
                if !state.is_suppressed(vk) {
                    state.set_suppressed(vk, true);
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(state.target_hwnd as *mut _)),
                            WM_HOTKEY,
                            WPARAM(id as usize),
                            LPARAM(0),
                        );
                    }
                }
                true
            });
            if swallow {
                return LRESULT(1);
            }
        }

        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    pub fn stop() {
        let runner = HOOK_RUNNER
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(runner) = runner {
            unsafe {
                let _ = PostThreadMessageW(runner.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            let _ = runner.handle.join();
        }
    }

    pub fn start(hwnd: HWND, bindings: Vec<(i32, HotkeySpec)>) -> Result<(), String> {
        stop();
        if bindings.is_empty() {
            return Ok(());
        }

        let target_hwnd = hwnd.0 as isize;
        let (tx, rx) = mpsc::sync_channel::<Result<u32, String>>(1);
        let handle = thread::Builder::new()
            .name("rhpicture-hotkey-hook".into())
            .spawn(move || {
                let mut msg = MSG::default();
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                }
                HOOK_STATE.with(|cell| {
                    *cell.borrow_mut() = Some(HookState {
                        target_hwnd,
                        bindings,
                        suppressed_vks: [0; 4],
                    });
                });

                let hook: HHOOK = match unsafe {
                    SetWindowsHookExW(
                        WH_KEYBOARD_LL,
                        Some(ll_keyboard_proc),
                        Some(crate::util::current_hinstance()),
                        0,
                    )
                } {
                    Ok(h) => h,
                    Err(e) => {
                        HOOK_STATE.with(|cell| {
                            *cell.borrow_mut() = None;
                        });
                        let _ = tx.send(Err(format!("安装底层快捷键监听失败：{e}")));
                        return;
                    }
                };

                let tid = unsafe { GetCurrentThreadId() };
                let _ = tx.send(Ok(tid));

                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
                    let _ = UnhookWindowsHookEx(hook);
                }
                HOOK_STATE.with(|cell| {
                    *cell.borrow_mut() = None;
                });
            })
            .map_err(|e| format!("启动快捷键监听线程失败：{e}"))?;

        match rx.recv() {
            Ok(Ok(thread_id)) => {
                *HOOK_RUNNER
                    .get_or_init(|| Mutex::new(None))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(HookRunner { thread_id, handle });
                Ok(())
            }
            Ok(Err(err)) => {
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = handle.join();
                Err("快捷键监听线程意外退出".into())
            }
        }
    }
}

#[cfg(windows)]
fn to_win32_modifiers(flags: u32) -> HOT_KEY_MODIFIERS {
    let mut m = MOD_NOREPEAT;
    if flags & MOD_FLAG_ALT != 0 {
        m |= MOD_ALT;
    }
    if flags & MOD_FLAG_CTRL != 0 {
        m |= MOD_CONTROL;
    }
    if flags & MOD_FLAG_SHIFT != 0 {
        m |= MOD_SHIFT;
    }
    if flags & MOD_FLAG_WIN != 0 {
        m |= MOD_WIN;
    }
    m
}

#[cfg(windows)]
pub fn unregister_all(hwnd: HWND) {
    hook_manager::stop();
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID_SCREENSHOT);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID_SCREENSHOT_COPY);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID_SCREENSHOT_PIN);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID_SCREENSHOT_SAVE);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID_DELAY_SCREENSHOT);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID_PIN_CLIPBOARD);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID_TOGGLE_PINS);
    }
}

#[cfg(windows)]
pub fn register_from_config(hwnd: HWND, cfg: &crate::config::AppConfig) -> Vec<String> {
    unregister_all(hwnd);
    let mut warnings = Vec::new();
    let mut hook_bindings: Vec<(i32, HotkeySpec)> = Vec::new();
    let slots = [
        (HOTKEY_ID_SCREENSHOT, "开始截图", &cfg.screenshot_hotkey),
        (HOTKEY_ID_SCREENSHOT_COPY, "截图并复制", &cfg.screenshot_copy_hotkey),
        (HOTKEY_ID_SCREENSHOT_PIN, "截图并贴图", &cfg.screenshot_pin_hotkey),
        (HOTKEY_ID_SCREENSHOT_SAVE, "截图并保存", &cfg.screenshot_save_hotkey),
        (HOTKEY_ID_DELAY_SCREENSHOT, "延时截图", &cfg.delay_screenshot_hotkey),
        (HOTKEY_ID_PIN_CLIPBOARD, "剪贴板贴图", &cfg.pin_clipboard_hotkey),
        (HOTKEY_ID_TOGGLE_PINS, "隐藏/显示贴图", &cfg.toggle_pins_hotkey),
    ];

    for (id, label, text) in slots {
        match HotkeySpec::parse(text) {
            Ok(Some(spec)) => {
                if spec.requires_hook() {
                    if hook_bindings.iter().any(|(_, existing)| *existing == spec) {
                        warnings.push(format!(
                            "{label}快捷键「{}」与其他快捷键重复",
                            spec.format()
                        ));
                    } else {
                        hook_bindings.push((id, spec));
                    }
                } else {
                    let res = unsafe {
                        RegisterHotKey(Some(hwnd), id, to_win32_modifiers(spec.modifiers), spec.vk)
                    };
                    if res.is_err() {
                        warnings.push(format!(
                            "{label}快捷键「{}」注册失败（可能已被其他程序占用）",
                            spec.format()
                        ));
                    }
                }
            }
            Ok(None) => {}
            Err(err) => warnings.push(format!("{label}快捷键无效：{err}")),
        }
    }

    if let Err(err) = hook_manager::start(hwnd, hook_bindings) {
        warnings.push(err);
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format_hotkeys() {
        let spec = HotkeySpec::parse("ctrl + alt + a").unwrap().unwrap();
        assert_eq!(spec.modifiers, MOD_FLAG_CTRL | MOD_FLAG_ALT);
        assert_eq!(spec.vk, b'A' as u32);
        assert_eq!(spec.format(), "Ctrl+Alt+A");
        assert!(!spec.requires_hook());

        let f1 = HotkeySpec::parse("F1").unwrap().unwrap();
        assert_eq!(f1.modifiers, 0);
        assert_eq!(f1.vk, 0x70);
        assert_eq!(f1.format(), "F1");
        assert!(!f1.requires_hook());

        let shift_f3 = HotkeySpec::parse("Shift+F3").unwrap().unwrap();
        assert_eq!(shift_f3.format(), "Shift+F3");

        let lctrl_a = HotkeySpec::parse("LCtrl+A").unwrap().unwrap();
        assert_eq!(lctrl_a.modifiers, MOD_FLAG_LCTRL);
        assert_eq!(lctrl_a.vk, b'A' as u32);
        assert_eq!(lctrl_a.format(), "LCtrl+A");
        assert!(lctrl_a.requires_hook());

        let rctrl_a = HotkeySpec::parse("RCtrl+A").unwrap().unwrap();
        assert_eq!(rctrl_a.modifiers, MOD_FLAG_RCTRL);
        assert_eq!(rctrl_a.vk, b'A' as u32);
        assert_eq!(rctrl_a.format(), "RCtrl+A");
        assert!(rctrl_a.requires_hook());

        let rctrl_shift_q = HotkeySpec::parse("RCtrl+Shift+Q").unwrap().unwrap();
        assert_eq!(rctrl_shift_q.modifiers, MOD_FLAG_RCTRL | MOD_FLAG_SHIFT);
        assert_eq!(rctrl_shift_q.format(), "RCtrl+Shift+Q");
        assert!(rctrl_shift_q.requires_hook());

        let leftctrl_alt_1 = HotkeySpec::parse("leftctrl + alt + 1").unwrap().unwrap();
        assert_eq!(leftctrl_alt_1.modifiers, MOD_FLAG_LCTRL | MOD_FLAG_ALT);
        assert_eq!(leftctrl_alt_1.format(), "LCtrl+Alt+1");

        let rightcontrol_f2 = HotkeySpec::parse("rightcontrol+f2").unwrap().unwrap();
        assert_eq!(rightcontrol_f2.modifiers, MOD_FLAG_RCTRL);
        assert_eq!(rightcontrol_f2.format(), "RCtrl+F2");

        let both_ctrl = HotkeySpec::parse("LCtrl+RCtrl+A").unwrap().unwrap();
        assert_eq!(both_ctrl.modifiers, MOD_FLAG_LCTRL | MOD_FLAG_RCTRL);
        assert_eq!(both_ctrl.format(), "LCtrl+RCtrl+A");

        let normalized = HotkeySpec::parse("Ctrl+RCtrl+A").unwrap().unwrap();
        assert_eq!(normalized.modifiers, MOD_FLAG_RCTRL);
        assert_eq!(normalized.format(), "RCtrl+A");

        assert_eq!(HotkeySpec::parse("").unwrap(), None);
        assert_eq!(HotkeySpec::parse("无").unwrap(), None);
        assert!(HotkeySpec::parse("Ctrl+Alt").is_err());
        assert!(HotkeySpec::parse("Ctrl+A+B").is_err());
    }

    #[test]
    fn matches_left_right_and_generic_ctrl_states() {
        let rctrl_q = HotkeySpec::parse("RCtrl+Q").unwrap().unwrap();
        let lctrl_q = HotkeySpec::parse("LCtrl+Q").unwrap().unwrap();
        let ctrl_q = HotkeySpec::parse("Ctrl+Q").unwrap().unwrap();
        let f1 = HotkeySpec::parse("F1").unwrap().unwrap();

        let state_rctrl = ModifierState {
            rctrl: true,
            ..Default::default()
        };
        let state_lctrl = ModifierState {
            lctrl: true,
            ..Default::default()
        };
        let state_both_ctrl = ModifierState {
            lctrl: true,
            rctrl: true,
            ..Default::default()
        };
        let state_rctrl_shift = ModifierState {
            rctrl: true,
            shift: true,
            ..Default::default()
        };
        let state_none = ModifierState::default();

        assert!(rctrl_q.matches_state(b'Q' as u32, state_rctrl));
        assert!(!rctrl_q.matches_state(b'Q' as u32, state_lctrl));
        assert!(!rctrl_q.matches_state(b'Q' as u32, state_both_ctrl));
        assert!(!rctrl_q.matches_state(b'Q' as u32, state_rctrl_shift));
        assert!(!rctrl_q.matches_state(b'W' as u32, state_rctrl));

        assert!(lctrl_q.matches_state(b'Q' as u32, state_lctrl));
        assert!(!lctrl_q.matches_state(b'Q' as u32, state_rctrl));
        assert!(!lctrl_q.matches_state(b'Q' as u32, state_both_ctrl));

        assert!(ctrl_q.matches_state(b'Q' as u32, state_lctrl));
        assert!(ctrl_q.matches_state(b'Q' as u32, state_rctrl));
        assert!(ctrl_q.matches_state(b'Q' as u32, state_both_ctrl));
        assert!(!ctrl_q.matches_state(b'Q' as u32, state_none));

        assert!(f1.matches_state(0x70, state_none));
        assert!(!f1.matches_state(0x70, state_lctrl));
        assert!(!f1.matches_state(0x70, state_rctrl));
    }
}
