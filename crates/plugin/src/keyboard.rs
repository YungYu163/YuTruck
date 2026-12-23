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
//!
//! 玩家用 Windows 輸入法打字時，按鍵先在這裏餵給輸入法組字
//! （`TranslateMessage`），系統候選窗與組字框被隱藏（UI-less sink、
//! WM_IME_SETCONTEXT 旗標與移出畫面三層，見 `typing`），
//! 選字看車機自家候選列；選定的字在這裏取走直接上到欄位，遊戲收不到鍵，也收不到
//! 字。組字訊息本身放行給遊戲，令輸入法介面如常更新。輸入法
//! 未能組字亦未打出字元時（例如遊戲視窗未取得 TSF 焦點），按鍵
//! 改走保底路由直接上字（見 `flush_pending_key`），實體鍵盤不會
//! 按下去甚麼都沒有。

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::{
    MSG, PM_REMOVE, TranslateMessage, WM_CHAR, WM_DEADCHAR, WM_KEYDOWN, WM_KEYUP, WM_NULL,
    WM_SYSCHAR, WM_SYSDEADCHAR, WM_SYSKEYDOWN, WM_SYSKEYUP,
};
use windows::core::{BOOL, PCSTR, s, w};

use crate::hooks::{guarded, hook};
use crate::{keybinds, log, typing};

type PeekMessageFn = unsafe extern "system" fn(*mut MSG, HWND, u32, u32, u32) -> BOOL;
type GetMessageFn = unsafe extern "system" fn(*mut MSG, HWND, u32, u32) -> BOOL;
type KeyStateFn = unsafe extern "system" fn(i32) -> i16;

// 四個被攔截函數的原始跳板地址，安裝鈎子時填入，啟用前就緒。
static TRAMPOLINE_PEEK_MESSAGE: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_GET_MESSAGE: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_ASYNC_KEY_STATE: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE_KEY_STATE: AtomicUsize = AtomicUsize::new(0);

// 輸入法訊息與選定字旗標（winuser.h／imm.h 的固定值）。
const WM_IME_COMPOSITION: u32 = 0x010f;
const WM_IME_CHAR: u32 = 0x0286;
const WM_IME_STARTCOMPOSITION: u32 = 0x010d;
const WM_IME_ENDCOMPOSITION: u32 = 0x010e;
/// 輸入法內容啟用訊息：lParam 旗標決定系統畫哪些輸入法窗。
const WM_IME_SETCONTEXT: u32 = 0x0281;
/// WM_IME_COMPOSITION 的 lParam 帶此旗標時，輸入法已選定字。
const GCS_RESULTSTR_FLAG: isize = 0x0800;

/// WM_CHAR 收到 UTF-16 高代理時暫存，等低代理到達才合成一字。
static PENDING_HIGH_SURROGATE: AtomicU32 = AtomicU32::new(0);
/// 修飾鍵目前是否按住（由訊息追蹤），用來放行切換輸入法的
/// 快捷鍵：打字期間若把 Win+空白、Ctrl+空白、Alt+Shift 的鍵
/// 吃掉，玩家便切不到中文輸入法。
static MOD_WIN: AtomicBool = AtomicBool::new(false);
static MOD_CTRL: AtomicBool = AtomicBool::new(false);
/// 打字期間選定的欄位編號（0 表示未打字），用來偵測打字結束。
static IME_MODE_SELECTION: AtomicU32 = AtomicU32::new(0);
/// WM_IME_SETCONTEXT 旗標清除是否已記錄（只記一次）。
static SETCONTEXT_LOGGED: AtomicBool = AtomicBool::new(false);
/// 打字結束後選定字寬限截止時刻（毫秒）：選字訊息可能在欄位
/// 選定已清除（點搜尋、收鍵盤、貨車開動）之後才到達，寬限內
/// 仍取走上欄位，免得最後選的字遺失或漏進遊戲。
static COMMIT_GRACE_UNTIL: AtomicU64 = AtomicU64::new(0);
const COMMIT_GRACE_MS: u64 = 2000;

/// 已餵給輸入法、等它組字或打出字元的按鍵（0 表示無）：輸入法
/// 正常時組字／字元訊息隨即到達並清掉它；輸入法未能組字（遊戲
/// 視窗未取得 TSF 焦點，玩家進遊戲直接打字時正是如此，要按 Win
/// 回到遊戲才正常）亦未打出字元時，改走保底路由直接上字，字母
/// 入車機拼音組字區出候選列，不會按下去甚麼都沒有。
static PENDING_KEY: AtomicU32 = AtomicU32::new(0);
static PENDING_SCANCODE: AtomicU32 = AtomicU32::new(0);
static PENDING_TICK: AtomicU64 = AtomicU64::new(0);
/// 保底路由已為哪個選定記錄過日誌（每個選定只記一次）。
static FALLBACK_LOGGED_FOR: AtomicU32 = AtomicU32::new(0);
/// 保底逾時：餵鍵後這麼久仍無組字／字元訊息，便直接上字。
const PENDING_TIMEOUT_MS: u64 = 200;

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
        // 打字期間每幀主動確保焦點與輸入法路由：首次開啟輸入欄
        // 時佇列可能空著，舊做法等訊息到達才確保，焦點永遠不
        // 啟用。內部節流 200 毫秒，執行緒不符自動跳過。
        if typing::typing() {
            guarded(|| {
                // SAFETY: 訊息泵所在執行緒（遊戲視窗執行緒）。
                unsafe { typing::ensure_ime_mode_pump() }
            });
        } else if IME_MODE_SELECTION.load(Ordering::Acquire) != 0
            || typing::view_restore_pending()
        {
            // 打字結束主動還原：舊做法只在下一則視窗訊息到達時
            // 還原輸入法內容與滑鼠捕捉，佇列空著便一直拖著，
            // 玩家要點一下滑鼠（產生訊息）才能轉動視角。訊息泵
            // 每幀檢查，結束即還原，無需點按。
            guarded(|| {
                let window: HWND = typing::last_window();
                if !window.0.is_null() {
                    // SAFETY: 訊息泵所在執行緒（遊戲視窗執行緒）。
                    unsafe {
                        release_typing_session(window);
                        // 視角還原自檢重試：一次還原未達標（前台
                        // 短暫不在遊戲、泵執行緒不是視窗執行緒）
                        // 在寬限內每幀重試至成功，連續多輪一致，
                        // 不再有時卡、有時不卡。
                        typing::restore_view_pending_pump();
                    }
                }
            });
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

/// 把 WM_CHAR 的一個 UTF-16 碼元上到欄位；代理對合成一字，
/// 落單的代理與控制字元丟棄。
fn push_char_unit(unit: u32) {
    if (0xd800..0xdc00).contains(&unit) {
        PENDING_HIGH_SURROGATE.store(unit, Ordering::Release);
        return;
    }
    let pending: u32 = PENDING_HIGH_SURROGATE.swap(0, Ordering::AcqRel);
    if (0xdc00..0xe000).contains(&unit) {
        if pending != 0 {
            let scalar: u32 = 0x10000 + ((pending - 0xd800) << 10) + (unit - 0xdc00);
            if let Some(character) = char::from_u32(scalar) {
                typing::push_text(&character.to_string());
            }
        }
        return;
    }
    if let Some(character) = char::from_u32(unit) {
        typing::push_text(&character.to_string());
    }
}

/// 過濾一則遊戲訊息：打字期間取走每個鍵的訊息（遊戲自己的鍵
/// 除外），改成 `WM_NULL`，每次按壓按打出的內容排隊；綁定生效
/// 期間按下的綁定鍵亦同。
/// 此鍵是否屬於切換輸入法的快捷鍵，打字期間亦放行給系統：
/// Win+空白／Ctrl+空白切換或開關輸入法；Shift（單獨按切換
/// 中英文模式，連 Alt／Ctrl 則切換配置）一律放行，否則玩家
/// 切了中文仍是英文模式。放行的只是視窗訊息，遊戲輪詢鍵
/// 狀態時仍看不到（見 `polling_hidden`），貨車不會因此移動。
fn is_input_switch_key(key: u32) -> bool {
    let shift: bool = matches!(key, 0x10 | 0xa0 | 0xa1);
    let space_with_modifier: bool =
        key == 0x20 && (MOD_WIN.load(Ordering::Acquire) || MOD_CTRL.load(Ordering::Acquire));
    shift || space_with_modifier
}

/// 按鍵訊息更新修飾鍵追蹤。
fn track_modifiers(key: u32, press: bool) {
    match key {
        0x5b | 0x5c => MOD_WIN.store(press, Ordering::Release),
        0x11 | 0xa2 | 0xa3 => MOD_CTRL.store(press, Ordering::Release),
        _ => {}
    }
}

/// 把等輸入法回應的按鍵改走保底路由直接上字（見 `PENDING_KEY`）；
/// 無等候按鍵時無事發生。
///
/// # Safety
/// 在遊戲視窗執行緒上呼叫（`typing::press` 的約定）。
unsafe fn flush_pending_key() {
    let key: u32 = PENDING_KEY.swap(0, Ordering::AcqRel);
    if key == 0 {
        return;
    }
    let scancode: u32 = PENDING_SCANCODE.load(Ordering::Acquire);
    let selected: u32 = typing::selection();
    if FALLBACK_LOGGED_FOR.load(Ordering::Acquire) != selected {
        FALLBACK_LOGGED_FOR.store(selected, Ordering::Release);
        log!("ime fallback: no composition or char after key, typing directly");
    }
    // SAFETY: 遊戲視窗執行緒上呼叫（呼叫者的約定）。
    unsafe { typing::press(key, scancode) };
}

/// 打字結束還原（只跑一次）：等輸入法回應的按鍵先保底上字，
/// 再還原輸入法內容、焦點與滑鼠捕捉，並開選定字寬限，令遲到
/// 的選定字訊息仍上欄位。
///
/// # Safety
/// 在遊戲視窗執行緒上呼叫。
unsafe fn release_typing_session(window: HWND) {
    if IME_MODE_SELECTION.swap(0, Ordering::AcqRel) == 0 {
        return;
    }
    COMMIT_GRACE_UNTIL.store(
        typing::tick_ms().saturating_add(COMMIT_GRACE_MS),
        Ordering::Release,
    );
    // SAFETY: 遊戲視窗執行緒上呼叫（呼叫者的約定）。
    unsafe {
        flush_pending_key();
        typing::release_ime(window);
    }
}

fn screen_message(msg: &mut MSG) {
    // 記錄遊戲視窗，供訊息泵主動確保焦點使用。
    typing::note_window(msg.hwnd);
    // 打字期間清掉系統輸入法窗的顯示旗標（組字窗／候選窗／
    // 指南窗全不畫，選字看車機自家候選列）：微軟官方遊戲
    // IME 做法是處理 WM_IME_SETCONTEXT 時把 lParam 設 0 再交
    // 預設處理。非打字期間不動，遊戲原生欄位照常。
    if typing::hide_system_ui() && msg.message == WM_IME_SETCONTEXT {
        msg.lParam = LPARAM(0);
        if !SETCONTEXT_LOGGED.swap(true, Ordering::AcqRel) {
            log!("ime hide: WM_IME_SETCONTEXT flags cleared");
        }
    }
    // 系統組字更新：同步組字串與候選到自家候選列（非拼音路徑；
    // 拼音已繞過系統輸入法，不會有這些訊息）。
    if typing::typing()
        && matches!(
            msg.message,
            WM_IME_STARTCOMPOSITION | WM_IME_ENDCOMPOSITION | WM_IME_COMPOSITION
        )
        && !msg.hwnd.0.is_null()
    {
        // SAFETY: 遊戲視窗的組字訊息，在其自己的執行緒上過濾。
        unsafe { typing::sync_ime_candidates(msg.hwnd) };
    }
    // 輸入法有回應（開始／結束組字、組字更新、打出字元）：等候
    // 的按鍵已由輸入法處理，清掉保底記錄，免得重複上字。
    if matches!(
        msg.message,
        WM_IME_STARTCOMPOSITION
            | WM_IME_ENDCOMPOSITION
            | WM_IME_COMPOSITION
            | WM_CHAR
            | WM_IME_CHAR
    ) {
        PENDING_KEY.store(0, Ordering::Release);
    } else if typing::typing() && PENDING_KEY.load(Ordering::Acquire) != 0 {
        // 輸入法無回應：放開該鍵時（組字串仍空）或逾時後，改走
        // 保底路由直接上字。組字串非空表示組字已開始（開始訊息
        // 可能排在放開訊息之後），清掉記錄不重複上字。
        let released_pending: bool =
            msg.message == WM_KEYUP && msg.wParam.0 as u32 == PENDING_KEY.load(Ordering::Acquire);
        let timed_out: bool =
            typing::tick_ms().saturating_sub(PENDING_TICK.load(Ordering::Acquire))
                >= PENDING_TIMEOUT_MS;
        if released_pending || timed_out {
            // SAFETY: 遊戲視窗的訊息，在其自己的執行緒上過濾。
            if unsafe { typing::ime_composing(msg.hwnd) } {
                PENDING_KEY.store(0, Ordering::Release);
            } else {
                // SAFETY: 同上（`flush_pending_key` 的約定）。
                unsafe { flush_pending_key() };
            }
        }
    }
    // 追蹤修飾鍵（不論是否打字中，免得狀態與實際按鍵脫節）。
    if is_key_transition(msg.message) {
        track_modifiers(msg.wParam.0 as u32, is_key_press(msg.message));
    }
    // 打字期間定期確保輸入法可用（見 `typing::ensure_ime_mode`，
    // 內部節流）：啟用 companion 選定的輸入法、恢復被遊戲停用的
    // 輸入法內容、母語模式只在配置改變時設一次。只在選定時設定
    // 一次會被遊戲隨後停用，玩家實體鍵盤便只能打出英文字母。
    if typing::typing() && !msg.hwnd.0.is_null() {
        IME_MODE_SELECTION.store(typing::selection(), Ordering::Release);
        // SAFETY: 遊戲視窗的訊息，在其自己的執行緒上過濾。
        unsafe { typing::ensure_ime_mode(msg.hwnd) };
    }
    // 打字結束：還原我們掛上的輸入法內容（見 `typing::release_ime`），
    // 並清掉選定記錄，下次選定重新設定母語模式。
    if !typing::typing()
        && !msg.hwnd.0.is_null()
        && IME_MODE_SELECTION.load(Ordering::Acquire) != 0
        && !matches!(
            msg.message,
            WM_IME_COMPOSITION | WM_CHAR | WM_IME_CHAR
        )
    {
        // 選定字／字元訊息先由下方分支取走上欄位，其後訊息或
        // 訊息泵才還原，免得還原搶在選定字之前令它遺失。
        // SAFETY: 遊戲視窗的訊息，在其自己的執行緒上過濾。
        unsafe { release_typing_session(msg.hwnd) };
    }
    let key: u32 = msg.wParam.0 as u32;
    let commit_session: bool = typing::typing()
        || IME_MODE_SELECTION.load(Ordering::Acquire) != 0
        || typing::tick_ms() <= COMMIT_GRACE_UNTIL.load(Ordering::Acquire);
    if commit_session {
        // 輸入法選定的字：直接上到欄位，訊息不交給遊戲（否則遊戲
        // 會經預設處理再收到一份 WM_CHAR）。組字中的其他訊息放行，
        // 令輸入法如常組字更新。
        if msg.message == WM_IME_COMPOSITION && msg.lParam.0 & GCS_RESULTSTR_FLAG != 0 {
            // SAFETY: 遊戲視窗的組字訊息，在其自己的執行緒上過濾
            // （`ime_result` 的約定）。
            let text: String = unsafe { typing::ime_result(msg.hwnd) };
            typing::push_text(&text);
            blank_message(msg);
            return;
        }
        // 輸入法直接送出的字元（英文模式、全形標點等）：同樣上欄位。
        if msg.message == WM_CHAR || msg.message == WM_IME_CHAR {
            // 寬限期只取選定字（非 ASCII 或輸入法字元）；打字已
            // 結束後的 ASCII 字元歸遊戲原生欄位，不誤捕。
            if !typing::typing() && msg.message == WM_CHAR && key < 128 {
                // 放行給遊戲（不改寫訊息）。
            } else {
                push_char_unit(key);
                blank_message(msg);
                return;
            }
            return;
        }
        // 輸入法自己的鍵訊息（WM_IME_KEYDOWN／UP）放行給遊戲的
        // 預設處理，輸入法才會組字；舊做法把它們改成空訊息，
        // 組字永遠不會開始。遊戲輪詢鍵狀態時仍看不到這些鍵。
    }
    // VK_PROCESSKEY 的放開亦放行：輸入法在放開時才判定部分切換
    // （例如 Shift 單按切中英文模式並上字）。
    let process_key_release: bool = msg.message == WM_KEYUP && key == 0xe5;
    let captured_for_typing: bool = typing::typing()
        && is_typing_message(msg.message)
        && !typing::stays_the_games(key)
        && !is_input_switch_key(key)
        && !process_key_release;
    if captured_for_typing && is_key_press(msg.message) {
        let scancode: u32 = message_scancode(msg.lParam.0);
        // SAFETY: 遊戲視窗的鍵訊息，在其自己的執行緒上過濾
        // （`press` 與 `feed_ime` 的約定）。
        unsafe {
            // 組字與否查輸入法實際組字串，不靠開始／結束訊息追蹤：
            // 結束訊息可能因遊戲停用輸入法內容而永遠不來，狀態卡在
            // 「組字中」時 Backspace 全被餵給輸入法，欄位刪不到字
            // （見 `typing::ime_composing`）。
            let composing: bool = typing::ime_composing(msg.hwnd);
            if msg.message == WM_KEYDOWN && typing::feed_ime(msg.hwnd, key, composing) {
                if !composing && key != 0xe5 {
                    // 未組字時餵給輸入法的字元鍵：先把上一鍵保底
                    // 上字（它等不到輸入法回應，保次序不遺失），
                    // 再記錄本鍵等回應；無回應時由放開／逾時保底。
                    // VK_PROCESSKEY（0xe5）是系統標記給輸入法的鍵，
                    // 本身打不出字元，不記錄。
                    flush_pending_key();
                    PENDING_SCANCODE.store(scancode, Ordering::Release);
                    PENDING_TICK.store(typing::tick_ms(), Ordering::Release);
                    PENDING_KEY.store(key, Ordering::Release);
                }
                // 餵給輸入法組字：它會把組字／選定字訊息排回佇列，
                // 由上面的分支取走上欄位；原鍵訊息隨後改成空訊息，
                // 遊戲收不到（打拼音的 w 不會變油門）。
                let _ = TranslateMessage(msg);
            } else {
                // 欄位自己的鍵（Enter／Backspace／Esc 等）：先把等
                // 輸入法回應的上一鍵保底上字，次序才正確（字母先
                // 上欄位，Enter 才送出）。
                flush_pending_key();
                typing::press(key, scancode);
            }
        }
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
