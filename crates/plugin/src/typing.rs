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
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use yestplay_shared::{InputMethodChoice, TypedKey, TypingState};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::Ime::{
    GCS_COMPSTR, GCS_RESULTSTR, HIMC, ImmGetCompositionStringW, ImmGetContext, ImmIsIME,
    ImmReleaseContext,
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
    #[link_name = "ImmGetDescriptionW"]
    fn imm_get_description(layout: usize, buffer: *mut u16, length: u32) -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
    #[link_name = "GetKeyboardLayoutList"]
    fn get_keyboard_layout_list(count: i32, list: *mut usize) -> i32;
    #[link_name = "ActivateKeyboardLayout"]
    fn activate_keyboard_layout(layout: usize, flags: u32) -> usize;
}

/// 已安裝鍵盤配置的輸入法名稱（英文配置等非輸入法返回空字串）。
///
/// # Safety
/// `layout` 須為 `GetKeyboardLayoutList` 列出的配置。
unsafe fn layout_description(layout: usize) -> String {
    // SAFETY: 以本地緩衝區呼叫 IMM（見上）；返回長度不含結尾零。
    unsafe {
        let mut buffer = [0u16; 128];
        let length: u32 = imm_get_description(layout, buffer.as_mut_ptr(), buffer.len() as u32);
        let units: usize = (length as usize).min(buffer.len());
        String::from_utf16_lossy(&buffer[..units])
    }
}

/// 配置是否正是玩家選定的輸入法：以輸入法名稱對照（中英文名稱
/// 都認，第三方拼音亦算拼音）；粵語拼音名稱含「拼音」，選拼音時
/// 要排除。英文選項認英語語言的非輸入法配置。
fn ime_matches(choice: InputMethodChoice, description: &str, layout: usize) -> bool {
    let lower: String = description.to_lowercase();
    let has = |names: &[&str]| names.iter().any(|name| lower.contains(name) || description.contains(name));
    match choice {
        InputMethodChoice::System => false,
        InputMethodChoice::Pinyin => {
            has(&["pinyin", "拼音"]) && !has(&["cantonese", "粵", "粤"])
        }
        InputMethodChoice::Cangjie => has(&["changjie", "cangjie", "倉頡", "仓颉"]),
        InputMethodChoice::Quick => has(&["quick", "速成"]),
        InputMethodChoice::Zhuyin => has(&["bopomofo", "phonetic", "注音"]),
        InputMethodChoice::Cantonese => has(&["cantonese", "jyutping", "粵語", "粤语", "粵拼", "粤拼"]),
        InputMethodChoice::English => {
            description.is_empty() && (layout & 0xffff) & 0x3ff == 0x09
        }
    }
}

// TSF（Text Services Framework）介面：微軟中文輸入法（拼音、倉頡、
// 速成、注音、粵語拼音）全是 TSF 文字服務，舊 IMM 的
// `ImmGetDescriptionW` 對它們一律返回空字串（IS_IME_KBDLAYOUT 檢查
// 不通過），以名稱對照 `GetKeyboardLayoutList` 因此永遠對不上，
// 遊戲執行緒一直停在英文配置，玩家實體鍵盤只能打出英文字母。
// 正確做法是經 TSF 列舉已安裝的輸入法 profile、以
// `GetLanguageProfileDescription` 取得名稱對照，再以
// `ActivateProfile` 啟用該 profile（只限本程序）。這裏手寫 COM
// vtable，不依賴 windows crate 的 TextServices 綁定簽名。
#[repr(C)]
#[derive(Clone, Copy)]
struct ComGuid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const fn com_guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> ComGuid {
    ComGuid { data1, data2, data3, data4 }
}

/// CLSID_TF_InputProcessorProfiles。
const CLSID_TF_INPUT_PROCESSOR_PROFILES: ComGuid =
    com_guid(0x33c5_3a50, 0xf456, 0x4884, [0xb0, 0x49, 0x85, 0xfd, 0x64, 0x3e, 0xcf, 0xed]);
/// IID_ITfInputProcessorProfiles。
const IID_TF_INPUT_PROCESSOR_PROFILES: ComGuid =
    com_guid(0x1f02_b6c5, 0x7842, 0x4ee6, [0x8a, 0x0b, 0x9a, 0x24, 0x18, 0x3a, 0x95, 0xca]);
/// IID_ITfInputProcessorProfileMgr。
const IID_TF_INPUT_PROCESSOR_PROFILE_MGR: ComGuid =
    com_guid(0x71c6_e74c, 0x0f28, 0x11d8, [0xa8, 0x2a, 0x00, 0x06, 0x5b, 0x84, 0x43, 0x5c]);

type ComQueryInterface =
    unsafe extern "system" fn(*mut std::ffi::c_void, *const ComGuid, *mut *mut std::ffi::c_void) -> i32;
type ComRelease = unsafe extern "system" fn(*mut std::ffi::c_void) -> u32;

/// ITfInputProcessorProfiles 的 vtable（只列到要用的方法）。
#[repr(C)]
struct ProfilesVtbl {
    query_interface: ComQueryInterface,
    add_ref: ComRelease,
    release: ComRelease,
    register: usize,
    unregister: usize,
    add_language_profile: usize,
    remove_language_profile: usize,
    enum_input_processor_info: usize,
    get_default_language_profile: usize,
    set_default_language_profile: usize,
    activate_language_profile: usize,
    get_active_language_profile: usize,
    get_language_profile_description: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *const ComGuid,
        u16,
        *const ComGuid,
        *mut *mut u16,
    ) -> i32,
}

/// ITfInputProcessorProfileMgr 的 vtable（只列到要用的方法）。
#[repr(C)]
struct ProfileMgrVtbl {
    query_interface: ComQueryInterface,
    add_ref: ComRelease,
    release: ComRelease,
    activate_profile: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        u32,
        u16,
        *const ComGuid,
        *const ComGuid,
        *mut std::ffi::c_void,
        u32,
    ) -> i32,
    deactivate_profile: usize,
    get_profile: usize,
    enum_profiles:
        unsafe extern "system" fn(*mut std::ffi::c_void, u16, *mut *mut std::ffi::c_void) -> i32,
}

/// IEnumTfInputProcessorProfiles 的 vtable（只列到要用的方法）。
#[repr(C)]
struct EnumProfilesVtbl {
    query_interface: ComQueryInterface,
    add_ref: ComRelease,
    release: ComRelease,
    clone: usize,
    next: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        u32,
        *mut TfInputProcessorProfile,
        *mut u32,
    ) -> i32,
}

/// TF_INPUTPROCESSORPROFILE。
#[repr(C)]
#[derive(Clone, Copy)]
struct TfInputProcessorProfile {
    profile_type: u32,
    langid: u16,
    clsid: ComGuid,
    guid_profile: ComGuid,
    catid: ComGuid,
    hkl_substitute: *mut std::ffi::c_void,
    caps: u32,
    hkl: *mut std::ffi::c_void,
    flags: u32,
}

#[link(name = "ole32")]
unsafe extern "system" {
    #[link_name = "CoCreateInstance"]
    fn co_create_instance(
        clsid: *const ComGuid,
        outer: *mut std::ffi::c_void,
        context: u32,
        iid: *const ComGuid,
        object: *mut *mut std::ffi::c_void,
    ) -> i32;
    #[link_name = "CoInitializeEx"]
    fn co_initialize_ex(reserved: *mut std::ffi::c_void, model: u32) -> i32;
}

#[link(name = "oleaut32")]
unsafe extern "system" {
    #[link_name = "SysFreeString"]
    fn sys_free_string(text: *mut u16);
}

#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "GetTickCount64"]
    fn get_tick_count64() -> u64;
}

/// 開機至今毫秒，用來節流輸入法設定與重試。
pub fn tick_ms() -> u64 {
    // SAFETY: 無引數的 Windows 函數。
    unsafe { get_tick_count64() }
}

/// 釋放一個 COM 物件（空指標不理）。
///
/// # Safety
/// `object` 須為 COM 介面指標或空。
unsafe fn release_com(object: *mut std::ffi::c_void) {
    if object.is_null() {
        return;
    }
    // SAFETY: 三個介面的 vtable 開頭同為 IUnknown（見上）。
    unsafe {
        let vtbl: *const ProfilesVtbl = *(object as *const *const ProfilesVtbl);
        let _ = ((*vtbl).release)(object);
    }
}

/// TSF profile 的顯示名稱（例如「微軟粵語拼音」）；取不到返回空。
///
/// # Safety
/// `profiles` 須為 ITfInputProcessorProfiles，`profile` 為其列舉結果。
unsafe fn profile_description(
    profiles: *mut std::ffi::c_void,
    profile: &TfInputProcessorProfile,
) -> String {
    // SAFETY: 以 profile 的 clsid／langid／guid 查詢名稱，BSTR 用後釋放。
    unsafe {
        let mut text: *mut u16 = std::ptr::null_mut();
        let vtbl: *const ProfilesVtbl = *(profiles as *const *const ProfilesVtbl);
        let hr: i32 = ((*vtbl).get_language_profile_description)(
            profiles,
            &profile.clsid,
            profile.langid,
            &profile.guid_profile,
            &mut text,
        );
        if hr < 0 || text.is_null() {
            return String::new();
        }
        // BSTR 前 4 位元組是位元組長度。
        let bytes: u32 = ((text as *const u8).sub(4) as *const u32).read_unaligned();
        let units: usize = (bytes as usize / 2).min(256);
        let description: String =
            String::from_utf16_lossy(std::slice::from_raw_parts(text, units));
        sys_free_string(text);
        description
    }
}

/// 經 TSF 啟用玩家選定的中文輸入法（只限遊戲程序，不影響其他
/// 程式）；成功返回 true。所選輸入法須已在 Windows 安裝。
///
/// # Safety
/// 在遊戲視窗執行緒上呼叫（TSF 狀態屬於該執行緒）。
unsafe fn activate_tsf_choice(choice: InputMethodChoice) -> bool {
    // SAFETY: 本執行緒上建立 TSF profile 物件、列舉並啟用（見上）。
    unsafe {
        let mut profiles: *mut std::ffi::c_void = std::ptr::null_mut();
        // CLSCTX_INPROC_SERVER = 1。
        let mut hr: i32 = co_create_instance(
            &CLSID_TF_INPUT_PROCESSOR_PROFILES,
            std::ptr::null_mut(),
            1,
            &IID_TF_INPUT_PROCESSOR_PROFILES,
            &mut profiles,
        );
        // CO_E_NOTINITIALIZED：本執行緒未初始化 COM，先初始化再試。
        if hr == -2147221008 {
            // COINIT_APARTMENTTHREADED = 2；不反初始化，留給遊戲用。
            let _ = co_initialize_ex(std::ptr::null_mut(), 2);
            hr = co_create_instance(
                &CLSID_TF_INPUT_PROCESSOR_PROFILES,
                std::ptr::null_mut(),
                1,
                &IID_TF_INPUT_PROCESSOR_PROFILES,
                &mut profiles,
            );
        }
        if hr < 0 || profiles.is_null() {
            log!("ime tsf: create profiles failed hr {:#010x}", hr as u32);
            return false;
        }
        let mut manager: *mut std::ffi::c_void = std::ptr::null_mut();
        let profiles_vtbl: *const ProfilesVtbl = *(profiles as *const *const ProfilesVtbl);
        hr = ((*profiles_vtbl).query_interface)(
            profiles,
            &IID_TF_INPUT_PROCESSOR_PROFILE_MGR,
            &mut manager,
        );
        if hr < 0 || manager.is_null() {
            log!("ime tsf: profile manager failed hr {:#010x}", hr as u32);
            release_com(profiles);
            return false;
        }
        // 按所選輸入法的慣常語言次序列舉（粵語／倉頡／速成先香港，
        // 注音先台灣，拼音先簡體），免得啟用了另一地區的同名輸入法。
        let langids: &[u16] = match choice {
            InputMethodChoice::Pinyin => &[0x0804, 0x1004, 0x0c04, 0x0404, 0x1404],
            InputMethodChoice::Zhuyin => &[0x0404, 0x0c04, 0x0804],
            _ => &[0x0c04, 0x0404, 0x0804, 0x1004, 0x1404],
        };
        let manager_vtbl: *const ProfileMgrVtbl = *(manager as *const *const ProfileMgrVtbl);
        let mut activated: bool = false;
        'languages: for langid in langids {
            let mut enumeration: *mut std::ffi::c_void = std::ptr::null_mut();
            hr = ((*manager_vtbl).enum_profiles)(manager, *langid, &mut enumeration);
            if hr < 0 || enumeration.is_null() {
                continue;
            }
            let enum_vtbl: *const EnumProfilesVtbl =
                *(enumeration as *const *const EnumProfilesVtbl);
            loop {
                let mut profile: TfInputProcessorProfile = std::mem::zeroed();
                let mut fetched: u32 = 0;
                hr = ((*enum_vtbl).next)(enumeration, 1, &mut profile, &mut fetched);
                if hr < 0 || fetched == 0 {
                    break;
                }
                // TF_PROFILETYPE_INPUTPROCESSOR = 1；鍵盤配置（2）不理。
                if profile.profile_type != 1 {
                    continue;
                }
                let description: String = profile_description(profiles, &profile);
                log!(
                    "ime profile langid {:#06x} {}",
                    profile.langid,
                    description
                );
                if ime_matches(choice, &description, profile.hkl as usize) {
                    // TF_IPPMF_FORPROCESS = 0x10000000：只啟用於遊戲程序；
                    // TF_IPPMF_ENABLEPROFILE = 0x2：一併啟用該 profile，
                    // 免得它在 Windows 設定中未啟用時啟用無效。
                    hr = ((*manager_vtbl).activate_profile)(
                        manager,
                        1,
                        profile.langid,
                        &profile.clsid,
                        &profile.guid_profile,
                        std::ptr::null_mut(),
                        0x1000_0002,
                    );
                    // 只啟用 profile 未必即時改變本執行緒的鍵盤配置
                    // （要等焦點切換），玩家隨即打字仍出英文字母；
                    // 直接切到該 profile 的鍵盤配置，下一鍵即組字。
                    if !profile.hkl.is_null() {
                        activate_keyboard_layout(profile.hkl as usize, 0);
                    }
                    log!(
                        "ime choice {:?}: {} (tsf langid {:#06x}) hr {:#010x} layout now {:#x}",
                        choice,
                        description,
                        profile.langid,
                        hr as u32,
                        layout_id()
                    );
                    activated = hr >= 0 && ime_layout();
                    release_com(enumeration);
                    break 'languages;
                }
            }
            release_com(enumeration);
        }
        if !activated {
            log!(
                "ime choice {:?}: no matching tsf profile installed in Windows",
                choice
            );
        }
        release_com(manager);
        release_com(profiles);
        activated
    }
}

/// 上次已成功啟用的輸入法代碼（u32::MAX 表示未啟用／已還原），
/// 與上次嘗試啟用的時間（節流失敗重試，免得每幀列舉 TSF）。
static LAST_IME_CHOICE: AtomicU32 = AtomicU32::new(u32::MAX);
static LAST_ACTIVATE_TICK: AtomicU64 = AtomicU64::new(0);

/// 把遊戲執行緒切換到玩家在 companion 選定的輸入法（跟隨系統時
/// 不動），返回該選擇。中文輸入法經 TSF 啟用（見
/// [`activate_tsf_choice`]），英文與舊 IMM 輸入法經鍵盤配置切換。
///
/// # Safety
/// 與 [`feed_ime`] 相同（切換本執行緒的輸入法）。
unsafe fn activate_chosen_ime() -> InputMethodChoice {
    let Some(bridge) = bridge::get() else {
        return InputMethodChoice::System;
    };
    let choice: InputMethodChoice =
        InputMethodChoice::from_code(bridge.host.ime_choice.load(Ordering::Acquire));
    if choice == InputMethodChoice::System {
        return choice;
    }
    // SAFETY: 讀取本執行緒配置並切換輸入法（見上）。
    unsafe {
        // 已啟用且目前配置仍是輸入法（中文）／英文配置（英文）：
        // 不重複啟用，玩家按 Shift 切英文模式亦不會被改回。
        if LAST_IME_CHOICE.load(Ordering::Acquire) == choice as u32 {
            let layout_ok: bool = if choice == InputMethodChoice::English {
                !ime_layout() && (layout_id() & 0xffff) & 0x3ff == 0x09
            } else {
                ime_layout()
            };
            if layout_ok {
                return choice;
            }
        }
        // 失敗重試節流：兩秒內不重複列舉。
        let now: u64 = tick_ms();
        if now.saturating_sub(LAST_ACTIVATE_TICK.load(Ordering::Acquire)) < 2000 {
            return choice;
        }
        LAST_ACTIVATE_TICK.store(now, Ordering::Release);
        if choice != InputMethodChoice::English && activate_tsf_choice(choice) {
            LAST_IME_CHOICE.store(choice as u32, Ordering::Release);
            return choice;
        }
        // 後備：舊 IMM 輸入法與英文配置經鍵盤配置名稱對照切換。
        let count: i32 = get_keyboard_layout_list(0, std::ptr::null_mut());
        if count <= 0 {
            return choice;
        }
        let mut layouts = vec![0usize; count as usize];
        let listed: i32 = get_keyboard_layout_list(count, layouts.as_mut_ptr());
        if listed <= 0 {
            return choice;
        }
        layouts.truncate(listed as usize);
        for layout in layouts {
            let description: String = layout_description(layout);
            if ime_matches(choice, &description, layout) {
                if layout != layout_id() {
                    activate_keyboard_layout(layout, 0);
                }
                log!("ime choice {:?}: {} ({:#x})", choice, description, layout);
                LAST_IME_CHOICE.store(choice as u32, Ordering::Release);
                return choice;
            }
        }
        log!(
            "ime choice {:?}: not installed in Windows, keeping current layout",
            choice
        );
        choice
    }
}

/// `ImmAssociateContextEx` 的旗標：恢復視窗的預設輸入法內容。
const IACE_DEFAULT: u32 = 0x0010;

/// 輸入法內容是否由我們在打字期間重新掛上（遊戲原本停用了它）：
/// 打字結束時要還原停用，免得駕駛期間輸入法吃掉遊戲鍵。
static WE_ASSOCIATED_IME: AtomicBool = AtomicBool::new(false);

/// 轉換模式的「母語輸入」位元（IME_CMODE_NATIVE）：清掉時拼音
/// 等輸入法處於英文模式，打出的全是英文字母。
const IME_CMODE_NATIVE: u32 = 0x0001;

/// 上次確保輸入法內容的時間（節流；遊戲可能在非文字欄位時停用
/// 輸入法內容，故打字期間要定期檢查並恢復），與上次已設母語模式
/// 的配置加選擇（只設一次，玩家按 Shift 切英文不會被改回）。
static LAST_ENSURE_TICK: AtomicU64 = AtomicU64::new(0);
static NATIVE_SET_FOR: AtomicUsize = AtomicUsize::new(usize::MAX);
static LOGGED_NO_CONTEXT: AtomicBool = AtomicBool::new(false);

// 視窗焦點啟用：玩家進遊戲直接開車機選欄打字時，遊戲視窗可能
// 未取得鍵盤焦點（前台是 companion、或焦點不在遊戲視窗），Windows
// 輸入法便沒有 TSF 焦點，組字永遠不開始，實體鍵盤按下去甚麼都
// 沒有；玩家按一次 Win 鍵再回到遊戲，焦點切換一輪後才正常。
// 這裏在選定欄位後主動把前台與焦點給遊戲視窗，效果等同玩家
// 自己按 Win 回來，不用他再按。
#[link(name = "user32")]
unsafe extern "system" {
    #[link_name = "GetForegroundWindow"]
    fn get_foreground_window() -> *mut std::ffi::c_void;
    #[link_name = "SetForegroundWindow"]
    fn set_foreground_window(window: *mut std::ffi::c_void) -> i32;
    #[link_name = "BringWindowToTop"]
    fn bring_window_to_top(window: *mut std::ffi::c_void) -> i32;
    #[link_name = "GetFocus"]
    fn get_focus() -> *mut std::ffi::c_void;
    #[link_name = "SetFocus"]
    fn set_focus(window: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    #[link_name = "GetAncestor"]
    fn get_ancestor(window: *mut std::ffi::c_void, flags: u32) -> *mut std::ffi::c_void;
    #[link_name = "GetWindowThreadProcessId"]
    fn get_window_thread_process_id(
        window: *mut std::ffi::c_void,
        process: *mut u32,
    ) -> u32;
    #[link_name = "AttachThreadInput"]
    fn attach_thread_input(attach: u32, attach_to: u32, connect: i32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "GetCurrentThreadId"]
    fn get_current_thread_id() -> u32;
}

/// 已為哪個選定啟用過前台（每個選定只啟用一次：玩家打字途中
/// 自己切去其他程式時不搶回來），與已檢查過 TSF 焦點的選定。
static FOCUS_ACTIVATED_FOR: AtomicU32 = AtomicU32::new(0);
static TSF_CHECKED_FOR: AtomicU32 = AtomicU32::new(0);

/// CLSID_TF_ThreadMgr 與 IID_ITfThreadMgr。
const CLSID_TF_THREAD_MGR: ComGuid =
    com_guid(0x529a_9e6b, 0x6587, 0x4f23, [0xab, 0x9e, 0x9c, 0x7d, 0x68, 0x3e, 0x3c, 0x50]);
const IID_TF_THREAD_MGR: ComGuid =
    com_guid(0xaa80_e801, 0x2021, 0x11d2, [0x93, 0xe0, 0x00, 0x60, 0xb0, 0x67, 0xb8, 0x6e]);

/// ITfThreadMgr 的 vtable（只列到要用的方法）。
#[repr(C)]
struct ThreadMgrVtbl {
    query_interface: ComQueryInterface,
    add_ref: ComRelease,
    release: ComRelease,
    activate: unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> i32,
    deactivate: unsafe extern "system" fn(*mut std::ffi::c_void) -> i32,
    create_document_mgr: usize,
    enum_document_mgrs: usize,
    get_focus: usize,
    set_focus: usize,
    associate_focus: usize,
    is_thread_focus: unsafe extern "system" fn(*mut std::ffi::c_void, *mut i32) -> i32,
}

/// 本執行緒是否已有 TSF 焦點（輸入法組字的前提）；查不到返回
/// `None`。只查詢不改變狀態：啟用與停用成對，焦點不動。
///
/// # Safety
/// 在遊戲視窗執行緒上呼叫（TSF 狀態屬於該執行緒）。
unsafe fn tsf_thread_focus() -> Option<bool> {
    // SAFETY: 本執行緒上建立 TSF thread manager、查詢後釋放（見上）。
    unsafe {
        let mut manager: *mut std::ffi::c_void = std::ptr::null_mut();
        // CLSCTX_INPROC_SERVER = 1。
        let mut hr: i32 = co_create_instance(
            &CLSID_TF_THREAD_MGR,
            std::ptr::null_mut(),
            1,
            &IID_TF_THREAD_MGR,
            &mut manager,
        );
        // CO_E_NOTINITIALIZED：本執行緒未初始化 COM，先初始化再試。
        if hr == -2147221008 {
            // COINIT_APARTMENTTHREADED = 2；不反初始化，留給遊戲用。
            let _ = co_initialize_ex(std::ptr::null_mut(), 2);
            hr = co_create_instance(
                &CLSID_TF_THREAD_MGR,
                std::ptr::null_mut(),
                1,
                &IID_TF_THREAD_MGR,
                &mut manager,
            );
        }
        if hr < 0 || manager.is_null() {
            return None;
        }
        let vtbl: *const ThreadMgrVtbl = *(manager as *const *const ThreadMgrVtbl);
        let mut client_id: u32 = 0;
        hr = ((*vtbl).activate)(manager, &mut client_id);
        if hr < 0 {
            release_com(manager);
            return None;
        }
        let mut focused: i32 = 0;
        hr = ((*vtbl).is_thread_focus)(manager, &mut focused);
        let _ = ((*vtbl).deactivate)(manager);
        release_com(manager);
        if hr < 0 {
            return None;
        }
        Some(focused != 0)
    }
}

/// 確保遊戲視窗有前台與鍵盤焦點，輸入法才有 TSF 焦點組字。
/// 前台不在遊戲時每個選定只啟用一次（免得玩家自己切走時搶回來）；
/// 焦點不在遊戲視窗時打字期間持續設定；前台與焦點都正確但 TSF
/// 仍無焦點時，做一次焦點循環（放開再設定），等同玩家按 Win
/// 回到遊戲觸發的那一輪切換。
///
/// # Safety
/// 與 [`feed_ime`] 相同（遊戲視窗執行緒上呼叫）。
unsafe fn ensure_window_focus(window: HWND, is_ime: bool) {
    let game: *mut std::ffi::c_void = window.0;
    if game.is_null() {
        return;
    }
    // SAFETY: 以遊戲視窗呼叫 user32 焦點函數（見上）。
    unsafe {
        // GA_ROOT = 2：前台與焦點以頂層視窗比較，子視窗亦算遊戲。
        let root: *mut std::ffi::c_void = {
            let ancestor: *mut std::ffi::c_void = get_ancestor(game, 2);
            if ancestor.is_null() { game } else { ancestor }
        };
        let foreground: *mut std::ffi::c_void = get_foreground_window();
        let selected: u32 = selection();
        if foreground != root {
            if FOCUS_ACTIVATED_FOR.load(Ordering::Acquire) == selected {
                return;
            }
            FOCUS_ACTIVATED_FOR.store(selected, Ordering::Release);
            // 附上前台執行緒的輸入佇列，繞過前台鎖定，把前台與
            // 焦點一併給遊戲視窗，之後解除附上。
            let foreground_thread: u32 =
                get_window_thread_process_id(foreground, std::ptr::null_mut());
            let current_thread: u32 = get_current_thread_id();
            let attached: bool = !foreground.is_null()
                && foreground_thread != 0
                && foreground_thread != current_thread
                && attach_thread_input(current_thread, foreground_thread, 1) != 0;
            let _ = set_foreground_window(root);
            let _ = bring_window_to_top(root);
            let _ = set_focus(game);
            if attached {
                let _ = attach_thread_input(current_thread, foreground_thread, 0);
            }
            log!(
                "ime focus: foreground {:#x} was not the game, activated game window {:#x}",
                foreground as usize,
                root as usize
            );
            return;
        }
        let focus: *mut std::ffi::c_void = get_focus();
        let focus_in_game: bool = !focus.is_null()
            && (focus == game || get_ancestor(focus, 2) == root);
        if !focus_in_game {
            let _ = set_focus(game);
            if FOCUS_ACTIVATED_FOR.load(Ordering::Acquire) != selected {
                FOCUS_ACTIVATED_FOR.store(selected, Ordering::Release);
                log!(
                    "ime focus: focus {:#x} was not the game window, set focus to {:#x}",
                    focus as usize,
                    game as usize
                );
            }
            return;
        }
        // 前台與焦點都正確：查 TSF 焦點。無焦點時組字不會開始，
        // 做一次焦點循環觸發 TSF 重新掛上預設文件。
        if is_ime && TSF_CHECKED_FOR.load(Ordering::Acquire) != selected {
            TSF_CHECKED_FOR.store(selected, Ordering::Release);
            match tsf_thread_focus() {
                Some(true) => log!("ime tsf focus: thread focus ok"),
                Some(false) => {
                    let _ = set_focus(std::ptr::null_mut());
                    let _ = set_focus(game);
                    log!("ime tsf focus: no thread focus, cycled window focus");
                }
                None => log!("ime tsf focus: could not query thread focus"),
            }
        }
    }
}

/// 打字期間定期呼叫（內部節流 200 毫秒）：確保遊戲視窗掛有輸入法
/// 內容、輸入法打開，並在選定欄位／切換配置後把母語（中文）模式
/// 設回一次，免得玩家切了中文仍打出英文。遊戲在非文字欄位時常
/// 停用輸入法內容（`ImmGetContext` 返回空），只在選定時設定一次
/// 會被遊戲隨後停用，組字永遠不會開始；這裏定期恢復預設內容，
/// 仍無則新建一個掛上。
///
/// # Safety
/// 與 [`feed_ime`] 相同。
pub unsafe fn ensure_ime_mode(window: HWND) {
    let now: u64 = tick_ms();
    if now.saturating_sub(LAST_ENSURE_TICK.load(Ordering::Acquire)) < 200 {
        return;
    }
    LAST_ENSURE_TICK.store(now, Ordering::Release);
    // SAFETY: 以遊戲視窗呼叫 IMM 函數；取得的輸入法內容在返回
    // 前釋放（見上）。
    unsafe {
        // 先切到玩家在 companion 選定的輸入法，再確保它打開並
        // 處於母語模式；玩家不用在遊戲內按 Win+空白切換。
        let choice: InputMethodChoice = activate_chosen_ime();
        let layout: usize = layout_id();
        let is_ime: bool = ime_layout();
        // 先確保遊戲視窗有前台與焦點（見 `ensure_window_focus`）：
        // 無焦點時輸入法沒有 TSF 焦點，組字永遠不開始，玩家要按
        // Win 回到遊戲才打到字。
        ensure_window_focus(window, is_ime);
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
                log!("ime ensure: restored input context for cab field");
            }
        }
        if context.0.is_null() {
            if !LOGGED_NO_CONTEXT.swap(true, Ordering::AcqRel) {
                log!(
                    "ime ensure: layout {:#x} ime {} no context, composition unavailable",
                    layout,
                    is_ime
                );
            }
            return;
        }
        LOGGED_NO_CONTEXT.store(false, Ordering::Release);
        imm_set_open_status(context, 1);
        // 母語模式只在配置或選擇改變時設一次。
        let native_key: usize = layout ^ ((choice as usize) << 56);
        if NATIVE_SET_FOR.load(Ordering::Acquire) != native_key {
            let mut conversion: u32 = 0;
            let mut sentence: u32 = 0;
            let conversion_known: bool =
                imm_get_conversion_status(context, &mut conversion, &mut sentence) != 0;
            if conversion_known && conversion & IME_CMODE_NATIVE == 0 {
                imm_set_conversion_status(context, conversion | IME_CMODE_NATIVE, sentence);
            }
            NATIVE_SET_FOR.store(native_key, Ordering::Release);
            log!(
                "ime ensure: layout {:#x} ime {} context {} conversion {:#x} native set",
                layout,
                is_ime,
                if had_context { "existing" } else { "restored" },
                conversion
            );
        }
        let _ = ImmReleaseContext(window, context);
    }
}

/// 打字結束時呼叫：若輸入法內容是我們在打字期間掛上的，還原
/// 遊戲原本的停用狀態，免得駕駛期間輸入法吃掉遊戲鍵；遊戲自己
/// 掛的內容不動，其原生文字欄位照常可用輸入法。
///
/// # Safety
/// 與 [`feed_ime`] 相同。
pub unsafe fn release_ime(window: HWND) {
    LAST_IME_CHOICE.store(u32::MAX, Ordering::Release);
    LAST_ACTIVATE_TICK.store(0, Ordering::Release);
    LAST_ENSURE_TICK.store(0, Ordering::Release);
    NATIVE_SET_FOR.store(usize::MAX, Ordering::Release);
    FOCUS_ACTIVATED_FOR.store(0, Ordering::Release);
    TSF_CHECKED_FOR.store(0, Ordering::Release);
    if !WE_ASSOCIATED_IME.swap(false, Ordering::AcqRel) {
        return;
    }
    // SAFETY: 以遊戲視窗呼叫 IMM 函數（見上）。
    unsafe {
        let _ = imm_associate_context(window, std::ptr::null_mut());
    }
    log!("ime context released after typing");
}

/// 輸入法目前是否真的在組字（組字串非空）。
///
/// 組字狀態不能只靠 WM_IME_STARTCOMPOSITION／ENDCOMPOSITION 訊息
/// 追蹤：遊戲停用輸入法內容時，結束訊息可能永遠不來，狀態便卡在
/// 「組字中」，之後 Backspace／Enter／Esc 全被餵給輸入法，變成
/// 控制字元被丟棄，欄位刪不到字也送不出。每次按鍵直接查實際
/// 組字串才是準：有組字才把鍵交輸入法編輯組字，否則歸欄位本身。
///
/// # Safety
/// 與 [`feed_ime`] 相同（遊戲視窗執行緒上呼叫）。
pub unsafe fn ime_composing(window: HWND) -> bool {
    // SAFETY: 以遊戲視窗呼叫 IMM 函數；取得的輸入法內容在返回前釋放。
    unsafe {
        let context = ImmGetContext(window);
        if context.0.is_null() {
            return false;
        }
        let bytes: i32 = ImmGetCompositionStringW(context, GCS_COMPSTR, None, 0);
        let _ = ImmReleaseContext(window, context);
        bytes > 0
    }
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
    fn chosen_ime_matches_by_description() {
        use InputMethodChoice::*;
        assert!(ime_matches(Pinyin, "Microsoft Pinyin", 0x0804_0804));
        assert!(ime_matches(Pinyin, "微軟拼音", 0x0404_0404));
        // 粵語拼音不是普通拼音，兩邊不能混。
        assert!(!ime_matches(Pinyin, "微軟粵語拼音", 0x0c04_0c04));
        assert!(ime_matches(Cantonese, "Microsoft Cantonese", 0x0c04_0c04));
        assert!(ime_matches(Cantonese, "微軟粵語", 0x0c04_0c04));
        assert!(ime_matches(Cantonese, "Microsoft Jyutping", 0x0c04_0c04));
        assert!(ime_matches(Cangjie, "Microsoft ChangJie", 0x0404_0404));
        assert!(ime_matches(Cangjie, "微軟倉頡", 0x0c04_0c04));
        assert!(ime_matches(Quick, "微軟速成", 0x0c04_0c04));
        assert!(!ime_matches(Cangjie, "微軟速成", 0x0c04_0c04));
        assert!(ime_matches(Zhuyin, "Microsoft Bopomofo", 0x0404_0404));
        assert!(ime_matches(Zhuyin, "微軟注音", 0x0404_0404));
        assert!(ime_matches(English, "", 0x0409_0409));
        assert!(!ime_matches(English, "", 0x0404_0404));
        assert!(!ime_matches(System, "Microsoft Pinyin", 0x0804_0804));
    }

    #[test]
    fn movement_threshold_is_in_kilometres_per_hour() {
        assert!(!truck_moving(0.0));
        assert!(!truck_moving(0.27));
        assert!(truck_moving(0.28));
        assert!(truck_moving(-1.0));
    }
}
