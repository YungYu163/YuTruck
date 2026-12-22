//! 用玩家自己的鍵盤往畫面上選定的文字欄位打字（橋接中的
//! [`yestplay_shared::TypingBlock`]）。
//!
//! 貨車靜止時選定欄位，鍵盤便歸欄位所有：每次按鍵按玩家 Windows
//! 鍵盤配置實際打出的內容（例如土耳其 Q 配置的 ı、ğ、ü，AltGr
//! 與重音鍵都正常）排隊送給應用程式，遊戲一律收不到，唯獨少數
//! 保留給遊戲自己的鍵除外（見 [`stays_the_games`]）。欄位不再
//! 選定（送出、選了結果、收起鍵盤、按 Esc）或貨車開動時，鍵盤
//! 歸還遊戲；開動之後必須重新選定欄位才會再接管，免得在紅燈前
//! 踩油門打出一個「w」（見 `SelectionGate`）。
//!
//! 玩家用 Windows 輸入法（拼音、倉頡、注音等）時，鍵先餵給輸入法
//! 組字（見 [`feed_ime`]），選定的字經 [`push_text`] 直接上到欄位，
//! 遊戲同樣收不到任何鍵；輸入法關閉或英文配置時維持原來逐鍵翻譯。

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use yestplay_shared::{TypedKey, TypingState};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::Ime::{
    GCS_RESULTSTR, HIMC, ImmGetCompositionStringW, ImmGetContext, ImmIsIME, ImmReleaseContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, GetKeyboardState, ToUnicodeEx, VK_APPS, VK_BACK, VK_CONTROL, VK_ESCAPE,
    VK_F1, VK_F24, VK_LWIN, VK_MENU, VK_PROCESSKEY, VK_RETURN, VK_RWIN, VK_SNAPSHOT,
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

/// 把一段已上字的文字（輸入法選定的字、WM_CHAR 字元）排隊送給
/// 應用程式；控制字元不送。
pub fn push_text(text: &str) {
    let Some(bridge) = bridge::get() else { return };
    for character in text.chars().filter(|character| !character.is_control()) {
        if !bridge.typing.keys.push(u32::from(character)) {
            log!("typing queue full, a key dropped");
        }
    }
}

/// 此鍵是否應交給 Windows 翻譯（`TranslateMessage`），而不是由
/// 我們逐鍵翻譯上字：系統已標記給輸入法的鍵（VK_PROCESSKEY）
/// 一律是；組字期間所有鍵都是（空格／數字選字、Enter 上字、
/// Esc 取消、Backspace 改拼音都歸輸入法）；未組字時只有會打出
/// 字元的鍵（字母、數字、空格、標點），Enter／Backspace／Esc／
/// Ctrl 快捷鍵仍歸欄位本身。
///
/// 不再以鍵盤配置是否為輸入法作閘門：配置判斷不到（例如輸入法
/// 掛在英文配置之下、TSF 輸入法回報不一）時，舊做法把字母逐個
/// 上字，玩家切了中文仍只出英文。交給 Windows 翻譯則兩邊都對：
/// 英文配置產生 WM_CHAR 由我們上欄位，中文輸入法則組字出候選窗。
///
/// # Safety
/// 在遊戲視窗執行緒上呼叫（讀取的鍵盤狀態屬於該執行緒）。
pub unsafe fn feed_ime(_window: HWND, key: u32, composing: bool) -> bool {
    // SAFETY: 呼叫者的約定（見上）。
    let ctrl: bool = !composing && unsafe { ctrl_only() };
    should_feed(key, composing, ctrl)
}

/// [`feed_ime`] 的純判斷部分，方便測試。
fn should_feed(key: u32, composing: bool, ctrl: bool) -> bool {
    if key == VK_PROCESSKEY.0 as u32 || composing {
        return true;
    }
    is_character_key(key) && !ctrl
}

/// 會打出字元的鍵：字母、數字、空格、數字鍵盤與標點鍵。
fn is_character_key(key: u32) -> bool {
    matches!(
        key,
        0x30..=0x39 // 數字列
            | 0x41..=0x5a // 字母
            | 0x20 // 空格
            | 0x60..=0x6f // 數字鍵盤
            | 0xba..=0xc0 // ; = , - . / `
            | 0xdb..=0xdf // [ \ ] ' 及 OEM 特殊鍵
            | 0xe2 // OEM 102（< > \）
    )
}

/// 單獨 Ctrl 是否按住（Ctrl 加 Alt 是 AltGr，會打出字元，不算）。
///
/// # Safety
/// 與 [`feed_ime`] 相同。
unsafe fn ctrl_only() -> bool {
    // SAFETY: 以本地變數呼叫 Windows 函數（見上）。
    unsafe {
        let mut keyboard_state = [0u8; 256];
        if GetKeyboardState(&mut keyboard_state).is_err() {
            return false;
        }
        let down = |vk: u16| keyboard_state[vk as usize] & 0x80 != 0;
        down(VK_CONTROL.0) && !down(VK_MENU.0)
    }
}

/// 目前選定的欄位編號（0 代表無），供鍵盤攔截判斷選定是否換了。
pub fn selection() -> u32 {
    match bridge::get() {
        Some(bridge) => bridge.typing.selection.load(Ordering::Acquire),
        None => 0,
    }
}

/// 本執行緒目前的鍵盤配置編號，供判斷玩家是否剛切換輸入法。
///
/// # Safety
/// 與 [`feed_ime`] 相同。
pub unsafe fn layout_id() -> usize {
    // SAFETY: 讀取本執行緒的鍵盤配置（見上）。
    unsafe { GetKeyboardLayout(0).0 as usize }
}

/// 目前配置是否為輸入法（拼音、倉頡、注音等），或中日韓語言
/// 配置（TSF 輸入法的 ImmIsIME 有時回報為否，故一併認語言）。
///
/// # Safety
/// 與 [`feed_ime`] 相同。
unsafe fn ime_layout() -> bool {
    // SAFETY: 讀取本執行緒的鍵盤配置（見上）。
    unsafe {
        let layout = GetKeyboardLayout(0);
        if ImmIsIME(layout).as_bool() {
            return true;
        }
        // 配置編號低 16 位是語言編號，其低 10 位是主語言：
        // 0x04 中文、0x11 日文、0x12 韓文。
        let primary_language: usize = (layout.0 as usize & 0xffff) & 0x3ff;
        matches!(primary_language, 0x04 | 0x11 | 0x12)
    }
}

// IMM 的開啟狀態與轉換模式設定。windows crate 的型別包裝與
// imm32 原始簽名不完全對應，這裏直接以原始簽名連結 imm32。
#[link(name = "imm32")]
unsafe extern "system" {
    #[link_name = "ImmSetOpenStatus"]
    fn imm_set_open_status(context: HIMC, open: i32) -> i32;
    #[link_name = "ImmGetConversionStatus"]
    fn imm_get_conversion_status(
        context: HIMC,
        conversion: *mut u32,
        sentence: *mut u32,
    ) -> i32;
    #[link_name = "ImmSetConversionStatus"]
    fn imm_set_conversion_status(context: HIMC, conversion: u32, sentence: u32) -> i32;
    #[link_name = "ImmAssociateContextEx"]
    fn imm_associate_context_ex(
        window: HWND,
        context: *mut std::ffi::c_void,
        flags: u32,
    ) -> i32;
    #[link_name = "ImmCreateContext"]
    fn imm_create_context() -> *mut std::ffi::c_void;
    #[link_name = "ImmAssociateContext"]
    fn imm_associate_context(
        window: HWND,
        context: *mut std::ffi::c_void,
    ) -> *mut std::ffi::c_void;
}

/// `ImmAssociateContextEx` 的旗標：恢復視窗的預設輸入法內容。
const IACE_DEFAULT: u32 = 0x0010;

/// 輸入法內容是否由我們在打字期間重新掛上（遊戲原本停用了它）：
/// 打字結束時要還原停用，免得駕駛期間輸入法吃掉遊戲鍵。
static WE_ASSOCIATED_IME: AtomicBool = AtomicBool::new(false);

/// 轉換模式的「母語輸入」位元（IME_CMODE_NATIVE）：清掉時拼音
/// 等輸入法處於英文模式，打出的全是英文字母。
const IME_CMODE_NATIVE: u32 = 0x0001;

/// 選定欄位或剛切換鍵盤配置時呼叫一次：確保遊戲視窗掛有輸入法
/// 內容、輸入法打開並設回母語（中文）模式，免得玩家切了中文仍
/// 打出英文。遊戲在非文字欄位時常停用輸入法內容（`ImmGetContext`
/// 返回空），舊做法遇空便放棄，組字永遠不會開始；這裏先恢復預設
/// 內容，仍無則新建一個掛上。只在選定／配置改變時呼叫，玩家
/// 之後按 Shift 切英文模式不會被改回。
///
/// # Safety
/// 與 [`feed_ime`] 相同。
pub unsafe fn ensure_ime_mode(window: HWND) {
    // SAFETY: 以遊戲視窗呼叫 IMM 函數；取得的輸入法內容在返回
    // 前釋放（見上）。
    unsafe {
        let layout: usize = layout_id();
        let is_ime: bool = ime_layout();
        let mut context = ImmGetContext(window);
        let had_context: bool = !context.0.is_null();
        if !had_context {
            let _ = imm_associate_context_ex(window, std::ptr::null_mut(), IACE_DEFAULT);
            context = ImmGetContext(window);
            if context.0.is_null() {
                let created: *mut std::ffi::c_void = imm_create_context();
                if !created.is_null() {
                    let _ = imm_associate_context(window, created);
                    context = ImmGetContext(window);
                }
            }
            if !context.0.is_null() {
                WE_ASSOCIATED_IME.store(true, Ordering::Release);
            }
        }
        if context.0.is_null() {
            log!(
                "ime ensure: layout {:#x} ime {} no context, composition unavailable",
                layout,
                is_ime
            );
            return;
        }
        imm_set_open_status(context, 1);
        let mut conversion: u32 = 0;
        let mut sentence: u32 = 0;
        let conversion_known: bool =
            imm_get_conversion_status(context, &mut conversion, &mut sentence) != 0;
        if conversion_known && conversion & IME_CMODE_NATIVE == 0 {
            imm_set_conversion_status(context, conversion | IME_CMODE_NATIVE, sentence);
        }
        let _ = ImmReleaseContext(window, context);
        log!(
            "ime ensure: layout {:#x} ime {} context {} conversion {:#x} native set",
            layout,
            is_ime,
            if had_context { "existing" } else { "restored" },
            conversion
        );
    }
}

/// 打字結束時呼叫：若輸入法內容是我們在打字期間掛上的，還原
/// 遊戲原本的停用狀態，免得駕駛期間輸入法吃掉遊戲鍵；遊戲自己
/// 掛的內容不動，其原生文字欄位照常可用輸入法。
///
/// # Safety
/// 與 [`feed_ime`] 相同。
pub unsafe fn release_ime(window: HWND) {
    if !WE_ASSOCIATED_IME.swap(false, Ordering::AcqRel) {
        return;
    }
    // SAFETY: 以遊戲視窗呼叫 IMM 函數（見上）。
    unsafe {
        let _ = imm_associate_context(window, std::ptr::null_mut());
    }
    log!("ime context released after typing");
}

/// 讀出輸入法剛選定的字（WM_IME_COMPOSITION 帶 GCS_RESULTSTR 時
/// 呼叫）；沒有選定字時返回空字串。
///
/// # Safety
/// 與 [`feed_ime`] 相同，且須在該訊息被處理前呼叫（選定字只在
/// 輸入法內容釋放前有效）。
pub unsafe fn ime_result(window: HWND) -> String {
    // SAFETY: 以遊戲視窗呼叫 IMM 函數；緩衝區大小先向 IMM 查詢，
    // 取得的輸入法內容在返回前釋放（見上）。
    unsafe {
        let context = ImmGetContext(window);
        if context.0.is_null() {
            return String::new();
        }
        let bytes: i32 = ImmGetCompositionStringW(context, GCS_RESULTSTR, None, 0);
        let mut text = String::new();
        if bytes > 0 {
            let mut buffer = vec![0u16; bytes as usize / 2];
            let copied: i32 = ImmGetCompositionStringW(
                context,
                GCS_RESULTSTR,
                Some(buffer.as_mut_ptr() as *mut std::ffi::c_void),
                bytes as u32,
            );
            if copied > 0 {
                let units: usize = (copied as usize / 2).min(buffer.len());
                text = String::from_utf16_lossy(&buffer[..units]);
            }
        }
        let _ = ImmReleaseContext(window, context);
        text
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
    fn character_keys_feed_the_ime_others_stay_with_the_field() {
        // 字母、數字、空格、標點會打出字元，餵輸入法組字。
        assert!(is_character_key(u32::from(b'Y')) && is_character_key(u32::from(b'1')));
        assert!(is_character_key(0x20) && is_character_key(0xbc) && is_character_key(0xe2));
        // Enter、Backspace、Esc、方向鍵未組字時歸欄位本身。
        assert!(!is_character_key(VK_RETURN.0 as u32));
        assert!(!is_character_key(VK_BACK.0 as u32) && !is_character_key(VK_ESCAPE.0 as u32));
        assert!(!is_character_key(0x25) && !is_character_key(VK_F1.0 as u32));
    }

    #[test]
    fn character_keys_always_go_to_windows_translation() {
        // 不論配置判斷如何，字母都交 Windows 翻譯：英文出 WM_CHAR，
        // 中文輸入法組字。Ctrl 快捷鍵與欄位自己的鍵不交。
        assert!(should_feed(u32::from(b'L'), false, false));
        assert!(should_feed(0x20, false, false));
        assert!(!should_feed(u32::from(b'V'), false, true));
        assert!(!should_feed(VK_RETURN.0 as u32, false, false));
        assert!(!should_feed(VK_BACK.0 as u32, false, false));
        // 組字期間 Enter／Backspace／Esc 歸輸入法；PROCESSKEY 一律交。
        assert!(should_feed(VK_RETURN.0 as u32, true, false));
        assert!(should_feed(VK_BACK.0 as u32, true, false));
        assert!(should_feed(VK_ESCAPE.0 as u32, true, false));
        assert!(should_feed(VK_PROCESSKEY.0 as u32, false, false));
    }

    #[test]
    fn movement_threshold_is_in_kilometres_per_hour() {
        assert!(!truck_moving(0.0));
        assert!(!truck_moving(0.27));
        assert!(truck_moving(0.28));
        assert!(truck_moving(-1.0));
    }
}
