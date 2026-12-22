//! 用玩家自己的鍵盤往畫面上選定的文字欄位打字（橋接中的
//! [`westplay_shared::TypingBlock`]）。
//!
//! 貨車靜止時選定欄位，鍵盤便歸欄位所有：每次按鍵按玩家 Windows
//! 鍵盤配置實際打出的內容（例如土耳其 Q 配置的 ı、ğ、ü，AltGr
//! 與重音鍵都正常）排隊送給應用程式，遊戲一律收不到，唯獨少數
//! 保留給遊戲自己的鍵除外（見 [`stays_the_games`]）。欄位不再
//! 選定（送出、選了結果、收起鍵盤、按 Esc）或貨車開動時，鍵盤
//! 歸還遊戲；開動之後必須重新選定欄位才會再接管，免得在紅燈前
//! 踩油門打出一個「w」（見 `SelectionGate`）。

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use westplay_shared::{TypedKey, TypingState};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, GetKeyboardState, ToUnicodeEx, VK_APPS, VK_BACK, VK_CONTROL, VK_ESCAPE,
    VK_F1, VK_F24, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN, VK_SNAPSHOT,
};

use crate::{bridge, log};

/// 快過這個速度便算貨車在移動，單位 km/h。
const MOVING_THRESHOLD_KMH: f32 = 1.0;

/// 鍵此刻是否往欄位打字（鍵盤鈎子在任何執行緒上讀取）。
static KEYS_CAPTURED: AtomicBool = AtomicBool::new(false);
static SELECTION_GATE: Mutex<SelectionGate> =
    Mutex::new(SelectionGate { last_seen: 0, allowed_for: 0 });

/// 玩家的鍵是否正往畫面欄位打字（因此除遊戲自己的鍵外都不傳給遊戲）。
pub fn typing() -> bool {
    KEYS_CAPTURED.load(Ordering::Acquire)
}

/// 貨車是否在移動：`speed` 為 m/s，換算 km/h 後與門檻比較。
fn truck_moving(speed: f32) -> bool {
    speed.abs() * 3.6 > MOVING_THRESHOLD_KMH
}

/// 每幀呼叫一次（貨車速度 `speed`，m/s；`paused` 為遊戲是否
/// 暫停）：按應用程式的欄位選定決定鍵是否打字，並把狀態公布
/// 給應用程式。
pub fn update(speed: f32, paused: bool) {
    let Some(bridge) = bridge::get() else { return };
    let block = &bridge.typing;
    let selection: u32 = if bridge::screen_on() {
        block.selection.load(Ordering::Acquire)
    } else {
        0
    };
    let moving: bool = truck_moving(speed);
    let state: TypingState = SELECTION_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .evaluate(selection, moving);
    // 暫停時（選單、遊戲地圖）鍵歸遊戲自己，但不放棄選定。
    let captured: bool = state == TypingState::Typing && !paused;
    if KEYS_CAPTURED.swap(captured, Ordering::AcqRel) != captured {
        log!("typing on the keyboard {}", if captured { "on" } else { "off" });
    }
    block.state.store(state as u32, Ordering::Release);
}

/// 何時接管鍵盤打字：由靜止時作出的選定開始，直到貨車開動；
/// 之後要等新的選定（應用程式每次選定編號都不同）。
#[derive(Debug, PartialEq)]
struct SelectionGate {
    /// 上次見到的選定編號，與獲准打字的選定編號（0 代表無）。
    last_seen: u32,
    allowed_for: u32,
}

impl SelectionGate {
    fn evaluate(&mut self, selection: u32, moving: bool) -> TypingState {
        if selection == 0 {
            self.last_seen = 0;
            self.allowed_for = 0;
            return TypingState::Off;
        }
        if selection != self.last_seen {
            self.last_seen = selection;
            self.allowed_for = if moving { 0 } else { selection };
        }
        if moving {
            self.allowed_for = 0;
        }
        if self.allowed_for == selection {
            TypingState::Typing
        } else {
            TypingState::Paused
        }
    }
}

/// 打字期間仍歸遊戲的鍵：功能鍵、Print Screen、Windows 鍵與
/// 選單鍵（截圖、遊戲自己的功能鍵用途、切換視窗）。
pub fn stays_the_games(key: u32) -> bool {
    let is_function_key: bool = (VK_F1.0 as u32..=VK_F24.0 as u32).contains(&key);
    let is_system_key: bool = [VK_SNAPSHOT, VK_LWIN, VK_RWIN, VK_APPS]
        .iter()
        .any(|candidate| candidate.0 as u32 == key);
    is_function_key || is_system_key
}

/// 同一批鍵以 DirectInput 掃描碼表示（擴展鍵帶 0x80）：F1–F15、
/// Print Screen（SysRq）、Windows 鍵與選單鍵。
pub fn stays_the_games_scancode(scancode: u32) -> bool {
    matches!(
        scancode,
        0x3b..=0x44 | 0x57 | 0x58 | 0x64..=0x66 | 0xb7 | 0xdb..=0xdd
    )
}

/// 打字期間按下的一個鍵（`key` 與其掃描碼）：按它打出的內容
/// 排隊送給應用程式。
///
/// # Safety
/// 在遊戲視窗執行緒上呼叫（讀取的鍵盤狀態屬於該執行緒）。
pub unsafe fn press(key: u32, scancode: u32) {
    // SAFETY: 在鍵盤狀態所屬的執行緒上（呼叫者的約定）。
    let codes: Vec<u32> = unsafe { translate_press(key, scancode) };
    let Some(bridge) = bridge::get() else { return };
    for code in codes {
        if !bridge.typing.keys.push(code) {
            log!("typing queue full, a key dropped");
        }
    }
}

/// 一次按鍵打出的內容：有自有含義的鍵（見 `special_meaning`），
/// 或玩家鍵盤配置給出的字元（重音鍵本身不打出字元，其重音
/// 等待下一個字母）。
///
/// # Safety
/// 與 [`press`] 相同。
unsafe fn translate_press(key: u32, scancode: u32) -> Vec<u32> {
    // SAFETY: 以本地變數呼叫 Windows 函數；鍵盤狀態屬於本執行緒
    // （呼叫者的約定）。
    unsafe {
        let mut keyboard_state = [0u8; 256];
        if GetKeyboardState(&mut keyboard_state).is_err() {
            return Vec::new();
        }
        let modifier_down = |vk: u16| keyboard_state[vk as usize] & 0x80 != 0;
        // 單獨的 Ctrl（Ctrl 加 Alt 是 AltGr，會打出字元）。
        let ctrl_only: bool = modifier_down(VK_CONTROL.0) && !modifier_down(VK_MENU.0);
        if let Some(meaning) = special_meaning(key, ctrl_only) {
            return meaning.map(|meaning_key| meaning_key as u32).into_iter().collect();
        }
        layout_characters(key, scancode, &keyboard_state)
    }
}

/// 按玩家鍵盤配置把按鍵翻成字元碼；配置不給字元時返回空。
///
/// # Safety
/// 與 [`press`] 相同，`keyboard_state` 為本執行緒的鍵盤狀態。
unsafe fn layout_characters(key: u32, scancode: u32, keyboard_state: &[u8; 256]) -> Vec<u32> {
    // SAFETY: 以本地緩衝區呼叫 Windows 函數（見上）。
    unsafe {
        let mut buffer = [0u16; 8];
        let layout = GetKeyboardLayout(0);
        let count: i32 = ToUnicodeEx(key, scancode, keyboard_state, &mut buffer, 0, Some(layout));
        if count <= 0 {
            return Vec::new();
        }
        String::from_utf16_lossy(&buffer[..count as usize])
            .chars()
            .filter(|character| !character.is_control())
            .map(u32::from)
            .collect()
    }
}

/// 打字期間有自有含義的鍵：`Some(Some(鍵))` 表示送出該含義，
/// `Some(None)` 表示不打出任何東西（其他 Ctrl 快捷鍵），
/// `None` 表示交由鍵盤配置翻成字元。
fn special_meaning(key: u32, ctrl: bool) -> Option<Option<TypedKey>> {
    match key {
        k if k == VK_BACK.0 as u32 => {
            Some(Some(if ctrl { TypedKey::WordBackspace } else { TypedKey::Backspace }))
        }
        k if k == VK_RETURN.0 as u32 => Some(Some(TypedKey::Enter)),
        k if k == VK_ESCAPE.0 as u32 => Some(Some(TypedKey::Escape)),
        k if k == u32::from(b'V') && ctrl => Some(Some(TypedKey::Paste)),
        _ if ctrl => Some(None),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_from_a_selection_made_standing_still_until_the_truck_moves() {
        let mut gate = SelectionGate { last_seen: 0, allowed_for: 0 };
        assert_eq!(gate.evaluate(0, false), TypingState::Off);
        // 靜止時選定：打字。
        assert_eq!(gate.evaluate(1, false), TypingState::Typing);
        assert_eq!(gate.evaluate(1, false), TypingState::Typing);
        // 開動：鍵歸還遊戲，停下後（紅燈前）仍歸遊戲。
        assert_eq!(gate.evaluate(1, true), TypingState::Paused);
        assert_eq!(gate.evaluate(1, false), TypingState::Paused);
        // 靜止時重新選定：再次打字。
        assert_eq!(gate.evaluate(2, false), TypingState::Typing);
        // 放棄選定（送出、Esc）：關閉。
        assert_eq!(gate.evaluate(0, false), TypingState::Off);
    }

    #[test]
    fn a_selection_made_while_moving_never_types() {
        let mut gate = SelectionGate { last_seen: 0, allowed_for: 0 };
        assert_eq!(gate.evaluate(5, true), TypingState::Paused);
        assert_eq!(gate.evaluate(5, false), TypingState::Paused);
        assert_eq!(gate.evaluate(6, false), TypingState::Typing);
        // 移動中換選定同樣不接管。
        assert_eq!(gate.evaluate(7, true), TypingState::Paused);
        assert_eq!(gate.evaluate(7, false), TypingState::Paused);
    }

    #[test]
    fn keys_with_meanings_of_their_own() {
        assert_eq!(special_meaning(VK_BACK.0 as u32, false), Some(Some(TypedKey::Backspace)));
        assert_eq!(special_meaning(VK_BACK.0 as u32, true), Some(Some(TypedKey::WordBackspace)));
        assert_eq!(special_meaning(VK_RETURN.0 as u32, false), Some(Some(TypedKey::Enter)));
        assert_eq!(special_meaning(VK_ESCAPE.0 as u32, false), Some(Some(TypedKey::Escape)));
        assert_eq!(special_meaning(u32::from(b'V'), true), Some(Some(TypedKey::Paste)));
        // 字母交由配置處理；加 Ctrl 則不打出任何東西。
        assert_eq!(special_meaning(u32::from(b'V'), false), None);
        assert_eq!(special_meaning(u32::from(b'C'), true), Some(None));
    }

    #[test]
    fn some_keys_stay_the_games() {
        assert!(stays_the_games(VK_F1.0 as u32) && stays_the_games(VK_SNAPSHOT.0 as u32));
        assert!(stays_the_games(VK_F24.0 as u32) && stays_the_games(VK_APPS.0 as u32));
        assert!(!stays_the_games(u32::from(b'W')) && !stays_the_games(VK_RETURN.0 as u32));
        // F5 與左 Windows 鍵的 DirectInput 掃描碼；W（0x11）不是。
        assert!(stays_the_games_scancode(0x3f) && stays_the_games_scancode(0xdb));
        assert!(stays_the_games_scancode(0x3b) && stays_the_games_scancode(0xdd));
        assert!(!stays_the_games_scancode(0x11) && !stays_the_games_scancode(0x00));
    }

    #[test]
    fn movement_threshold_is_in_kilometres_per_hour() {
        assert!(!truck_moving(0.0));
        assert!(!truck_moving(0.27));
        assert!(truck_moving(0.28));
        assert!(truck_moving(-1.0));
    }
}
