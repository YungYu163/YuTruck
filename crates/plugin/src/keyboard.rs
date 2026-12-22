//! 畫面互動的鍵盤攔截。
//!
//! 遊戲由視窗訊息讀鍵，部分鍵則以 `GetAsyncKeyState`／
//! `GetKeyState` 輪詢。玩家往畫面欄位打字期間（見 `typing`），
//! 除少數保留給遊戲自己的鍵外，所有鍵都不交給遊戲：訊息在遊戲
//! 訊息迴圈處理前被取走（不會變成遊戲的按鍵或輸入字元），輪詢
//! 則一律回報放開；每次按壓按它打出的內容送給應用程式。其他
//! 時候所有鍵都照常傳給遊戲，不論互動鍵是否按住，讓鍵盤玩家
//! 使用畫面時仍能轉向與煞車；唯一例外是綁定到畫面的鍵，在其
//! 綁定生效期間按下時，整次按壓連同放開都攔下（見 `keybinds`）。

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::{
    MSG, PM_REMOVE, WM_CHAR, WM_DEADCHAR, WM_KEYDOWN, WM_KEYUP, WM_NULL, WM_SYSCHAR,
    WM_SYSDEADCHAR, WM_SYSKEYDOWN, WM_SYSKEYUP,
};
use windows::core::{BOOL, PCSTR, s, w};

use crate::hooks::{guarded, hook};
use crate::{keybinds, typing};

type PeekMessageFn = unsafe extern "system" fn(*mut MSG, HWND, u32, u32, u32) -> BOOL;
type GetMessageFn = unsafe extern "system" fn(*mut MSG, HWND, u32, u32) -> BOOL;
type KeyStateFn = unsafe extern "system" fn(i32) -> i16;

// 四個被攔截函數的原始跳板地址，安裝鈎子時填入，啟用前就緒。
static TRAMPOLINE_PEEK_MESSAGE: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_GET_MESSAGE: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_ASYNC_KEY_STATE: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_KEY_STATE: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// 在遊戲程序內、鈎子啟用之前呼叫（見 [`crate::hooks::enable_all`]）。
pub unsafe fn install() -> Result<(), String> {
    // SAFETY: user32 自己的匯出函數，以簽名完全相同的攔截函數掛鈎（見下）。
    unsafe {
        let user32 = GetModuleHandleW(w!("user32.dll")).map_err(|e| format!("user32.dll: {e}"))?;
        let targets: [(PCSTR, *mut c_void, &AtomicUsize, &str); 4] = [
            (s!("PeekMessageW"), detour_peek_message as *mut c_void, &TRAMPOLINE_PEEK_MESSAGE, "PeekMessageW"),
            (s!("GetMessageW"), detour_get_message as *mut c_void, &TRAMPOLINE_GET_MESSAGE, "GetMessageW"),
            (s!("GetAsyncKeyState"), detour_async_key_state as *mut c_void, &TRAMPOLINE_ASYNC_KEY_STATE, "GetAsyncKeyState"),
            (s!("GetKeyState"), detour_key_state as *mut c_void, &TRAMPOLINE_KEY_STATE, "GetKeyState"),
        ];
        for (export, detour, trampoline, name) in targets {
            let target =
                GetProcAddress(user32, export).ok_or_else(|| format!("{name} not found in user32.dll"))?;
            hook(target as usize, detour, trampoline, name)?;
        }
        Ok(())
    }
}

/// # Safety
/// 由 Windows 的呼叫者代替 `PeekMessageW` 呼叫，引數相同。
unsafe extern "system" fn detour_peek_message(
    msg: *mut MSG,
    window: HWND,
    min: u32,
    max: u32,
    remove: u32,
) -> BOOL {
    // SAFETY: 跳板在鈎子啟用前已存好（先 `install`，後 `enable_all`），
    // 故為原始函數；`msg` 屬於呼叫者，由原始函數寫入，只在有訊息時過濾。
    unsafe {
        let original: PeekMessageFn =
            std::mem::transmute(TRAMPOLINE_PEEK_MESSAGE.load(Ordering::Acquire));
        let result: BOOL = original(msg, window, min, max, remove);
        // 只窺看不取走的訊息仍留在佇列，待遊戲取走時才過濾。
        if result.as_bool() && !msg.is_null() && remove & PM_REMOVE.0 != 0 {
            guarded(|| screen_message(&mut *msg));
        }
        result
    }
}

/// # Safety
/// 代替 `GetMessageW` 呼叫，引數相同。
unsafe extern "system" fn detour_get_message(
    msg: *mut MSG,
    window: HWND,
    min: u32,
    max: u32,
) -> BOOL {
    // SAFETY: 與 `detour_peek_message` 相同：原始函數，以及呼叫者
    // 已被填好的 `msg`。
    unsafe {
        let original: GetMessageFn =
            std::mem::transmute(TRAMPOLINE_GET_MESSAGE.load(Ordering::Acquire));
        let result: BOOL = original(msg, window, min, max);
        // 0 是 WM_QUIT，−1 是錯誤，兩者都不是要過濾的訊息。
        if result.0 > 0 && !msg.is_null() {
            guarded(|| screen_message(&mut *msg));
        }
        result
    }
}

/// 兩個鍵狀態查詢共用的攔截邏輯：先取真實狀態，被隱藏的鍵改報放開。
/// 我們自己的呼叫（在 `guarded` 之內）拿到的是真實狀態。
fn mask_hidden_key(mut state: i16, key: i32) -> i16 {
    guarded(|| {
        if polling_hidden(key as u32) {
            state = 0;
        }
    });
    state
}

/// # Safety
/// 代替 `GetAsyncKeyState` 呼叫，引數相同。
unsafe extern "system" fn detour_async_key_state(key: i32) -> i16 {
    // SAFETY: 跳板在鈎子啟用前已存好，故為原始函數。
    unsafe {
        let original: KeyStateFn =
            std::mem::transmute(TRAMPOLINE_ASYNC_KEY_STATE.load(Ordering::Acquire));
        mask_hidden_key(original(key), key)
    }
}

/// # Safety
/// 代替 `GetKeyState` 呼叫，引數相同。
unsafe extern "system" fn detour_key_state(key: i32) -> i16 {
    // SAFETY: 跳板在鈎子啟用前已存好，故為原始函數。
    unsafe {
        let original: KeyStateFn =
            std::mem::transmute(TRAMPOLINE_KEY_STATE.load(Ordering::Acquire));
        mask_hidden_key(original(key), key)
    }
}

/// 遊戲輪詢時 `key` 是否一律看似放開：打字期間除遊戲自己的鍵外
/// 全部隱藏，綁定生效的綁定鍵亦然（見 `keybinds`）。
fn polling_hidden(key: u32) -> bool {
    (typing::typing() && !typing::stays_the_games(key)) || keybinds::taken(key)
}

/// 訊息是否屬於鍵盤按壓／放開（不含字元訊息）。
fn is_key_transition(message: u32) -> bool {
    matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP)
}

/// 訊息是否為鍵按下。
fn is_key_press(message: u32) -> bool {
    matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN)
}

/// 訊息是否為打字期間要攔下的鍵盤／字元訊息。
fn is_typing_message(message: u32) -> bool {
    matches!(
        message,
        WM_KEYDOWN
            | WM_SYSKEYDOWN
            | WM_KEYUP
            | WM_SYSKEYUP
            | WM_CHAR
            | WM_SYSCHAR
            | WM_DEADCHAR
            | WM_SYSDEADCHAR
    )
}

/// 由訊息 `lParam` 取掃描碼，擴展鍵另加 0x100（位元 16–23 與 24）。
fn message_scancode(lparam: isize) -> u32 {
    ((lparam >> 16) & 0xff) as u32 | (((lparam >> 24) & 1) as u32) << 8
}

/// 把訊息改寫成空訊息，遊戲處理它時無事發生。
fn blank_message(msg: &mut MSG) {
    msg.message = WM_NULL;
    msg.wParam = WPARAM(0);
    msg.lParam = LPARAM(0);
}

/// 過濾一則遊戲訊息：打字期間取走每個鍵的訊息（遊戲自己的鍵
/// 除外），改成 `WM_NULL`，每次按壓按打出的內容排隊；綁定生效
/// 期間按下的綁定鍵亦同。
fn screen_message(msg: &mut MSG) {
    let key: u32 = msg.wParam.0 as u32;
    let captured_for_typing: bool = typing::typing()
        && is_typing_message(msg.message)
        && !typing::stays_the_games(key);
    if captured_for_typing && is_key_press(msg.message) {
        let scancode: u32 = message_scancode(msg.lParam.0);
        // SAFETY: 遊戲視窗的鍵訊息，在其自己的執行緒上過濾
        // （`press` 的約定）。
        unsafe { typing::press(key, scancode) };
    }
    // 綁定到畫面的鍵：歸畫面的按壓完全不屬於遊戲，放開亦然
    // （在 ATS 1.62，Alt+1 的 1 放開仍切走了駕駛室視角）。
    let claimed_by_binding: bool = !captured_for_typing
        && is_key_transition(msg.message)
        && keybinds::take_message(
            keybinds::sided(key, msg.lParam.0),
            is_key_press(msg.message),
        );
    if captured_for_typing || claimed_by_binding {
        blank_message(msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_keyboard_messages() {
        assert!(is_key_press(WM_KEYDOWN) && is_key_press(WM_SYSKEYDOWN));
        assert!(!is_key_press(WM_KEYUP) && !is_key_press(WM_CHAR));
        assert!(is_key_transition(WM_KEYUP) && is_key_transition(WM_SYSKEYUP));
        assert!(!is_key_transition(WM_CHAR) && !is_key_transition(WM_NULL));
        assert!(is_typing_message(WM_CHAR) && is_typing_message(WM_DEADCHAR));
        assert!(is_typing_message(WM_SYSCHAR) && is_typing_message(WM_SYSDEADCHAR));
        assert!(!is_typing_message(WM_NULL));
    }

    #[test]
    fn extracts_scancode_with_extended_bit() {
        assert_eq!(message_scancode(0x11 << 16), 0x11);
        assert_eq!(message_scancode(1 << 24 | 0x1d << 16), 0x11d);
        assert_eq!(message_scancode(0), 0);
    }
}
