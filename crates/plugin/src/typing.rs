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
/// 系統選字條隱藏寬限截止（毫秒）：選定刷新、打字剛結束選定字
/// 遲到等空檔，`typing()` 可能短暫為假，候選元素在此刻 Begin
/// 會拿到 pbShow=1 畫出系統條，其後 Update 無 pbShow 可再藏，
/// 左上角選字條便回來（Yu 實機）。ensure 期間持續續期，結束
/// 後再寬限兩秒，空檔一律隱藏。
static UI_HIDE_UNTIL: AtomicU64 = AtomicU64::new(0);

/// 此刻是否應隱藏系統選字條：打字中、欄位仍選定（刷新空檔
/// 選定編號不為零），或在隱藏寬限內。
pub fn hide_system_ui() -> bool {
    typing() || selection() != 0 || tick_ms() <= UI_HIDE_UNTIL.load(Ordering::Acquire)
}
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
/// 選單鍵（截圖、遊戲自己的功能鍵用途、切換視窗）、滑鼠鍵
/// （VK_LBUTTON 至 VK_XBUTTON2，0x01–0x06），以及 Alt
/// （VK_MENU／VK_LMENU）：Alt 是畫面互動召喚滑鼠鍵，打字接管
/// 吃掉它會令玩家打完字按 Alt 召喚不到滑鼠、鬆開視角亦卡死
/// （Yu 實機）。Alt 本身不打出字元，放行不影響組字；AltGr
/// 字元仍由字母鍵翻譯（鍵盤狀態照常讀到修飾鍵）。
pub fn stays_the_games(key: u32) -> bool {
    let is_function_key: bool = (VK_F1.0 as u32..=VK_F24.0 as u32).contains(&key);
    let is_system_key: bool = [VK_SNAPSHOT, VK_LWIN, VK_RWIN, VK_APPS]
        .iter()
        .any(|candidate| candidate.0 as u32 == key);
    let is_mouse_button: bool = (0x01..=0x06).contains(&key);
    let is_alt: bool = key == VK_MENU.0 as u32 || key == 0xa4 || key == 0xa5;
    is_function_key || is_system_key || is_mouse_button || is_alt
}

/// 同一批鍵以 DirectInput 掃描碼表示（擴展鍵帶 0x80）：F1–F15、
/// Print Screen（SysRq）、Windows 鍵與選單鍵。
pub fn stays_the_games_scancode(scancode: u32) -> bool {
    matches!(
        scancode,
        0x38 | 0x3b..=0x44 | 0x57 | 0x58 | 0x64..=0x66 | 0xb7 | 0xdb..=0xdd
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
        // 選定字不可因佇列瞬間塞滿（候選同步段落佔位）而遺失：
        // 主機每幀取走佇列，短暫重試等它騰空，逾時才放棄並記錄。
        let mut pushed: bool = bridge.typing.keys.push(u32::from(character));
        for _ in 0..50 {
            if pushed {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
            pushed = bridge.typing.keys.push(u32::from(character));
        }
        if !pushed {
            log!("typing queue full, a committed character dropped");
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
    // 拼音掛鈎系統輸入法運算（微軟拼音雲詞庫與學習能力），候選經
    // TSF UI-less 讀入自家候選列、系統選字條三層隱藏（見
    // `install_uiless_sink`）。只有掛鈎讀不到候選降級後（見
    // `sync_ime_candidates`），拼音才繞過系統輸入法，字母直接送
    // 頁面自家拼音組字區，保證不出現無字可選。
    // SAFETY: 遊戲視窗執行緒上讀本執行緒配置（呼叫者的約定）。
    // 頁面鍵盤切英文（地球鍵）：字母逐鍵上欄位，絕不餵系統
    // 拼音。舊做法插件不知頁面語言，ensure 又把 conversion 補
    // 回 native，玩家切英文仍組中文拼音、英文打不出來。
    if english_keyboard() {
        return false;
    }
    // Yu 拍板不用掛鈎微軟拼音：拼音一律自家詞庫，字母不餵系統。
    if pinyin_route(ime_choice(), unsafe { layout_id() }) {
        return false;
    }
    // SAFETY: 呼叫者的約定（見上）。
    let ctrl: bool = !composing && unsafe { ctrl_only() };
    should_feed(key, composing, ctrl)
}

/// 玩家在 companion 選定的輸入法（橋接區代碼）。
pub fn ime_choice() -> InputMethodChoice {
    match bridge::get() {
        Some(bridge) => {
            InputMethodChoice::from_code(bridge.host.ime_choice.load(Ordering::Acquire))
        }
        None => InputMethodChoice::System,
    }
}

/// 是否走拼音掛鈎／降級路線：companion 選拼音，或跟隨系統而
/// 目前配置為中文（Yu 實機日誌無 ime route 行，companion 當時
/// 非拼音選擇，系統拼音組字卻無路線接管）。跟隨系統而配置
/// 非中文時不接管，維持系統路徑。
fn pinyin_route(choice: InputMethodChoice, layout: usize) -> bool {
    choice == InputMethodChoice::Pinyin
        || (choice == InputMethodChoice::System && (layout & 0xffff) & 0x3ff == 0x04)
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

/// 頁面鍵盤是否為英文（地球鍵切換，經橋接區告知）。
pub fn english_keyboard() -> bool {
    match bridge::get() {
        Some(bridge) => bridge.typing.english.load(Ordering::Acquire) != 0,
        None => false,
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

/// IMM 組字窗／候選窗位置結構（imm.h 的 COMPOSITIONFORM／
/// CANDIDATEFORM）：把系統窗移到畫面外作降級，見
/// [`hide_system_ime_windows`]。
#[repr(C)]
struct ImePoint {
    x: i32,
    y: i32,
}

#[repr(C)]
struct ImeRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct CompositionForm {
    style: u32,
    current_pos: ImePoint,
    area: ImeRect,
}

#[repr(C)]
struct CandidateForm {
    index: u32,
    style: u32,
    current_pos: ImePoint,
    area: ImeRect,
}

#[link(name = "imm32")]
unsafe extern "system" {
    #[link_name = "ImmSetCompositionWindow"]
    fn imm_set_composition_window(context: HIMC, form: *const CompositionForm) -> i32;
    #[link_name = "ImmSetCandidateWindow"]
    fn imm_set_candidate_window(context: HIMC, form: *const CandidateForm) -> i32;
}

/// 把系統組字窗與候選窗移到畫面外（降級層）：TSF UI-less
/// （見 [`install_uiless_sink`]）是正道，但個別輸入法不支援
/// UIElement 時仍會自己畫窗；位置移出畫面至少不遮遊戲畫面，
/// 選字改看車機自家候選列。打字期間定期呼叫，輸入法改回
/// 位置亦會再被移走。
///
/// # Safety
/// `context` 須為遊戲視窗有效的輸入法內容。
unsafe fn hide_system_ime_windows(context: HIMC) {
    // CFS_POINT = 0x0002、 CFS_CANDIDATEPOS = 0x0040。
    let composition = CompositionForm {
        style: 0x0002,
        current_pos: ImePoint { x: -10000, y: -10000 },
        area: ImeRect { left: -10000, top: -10000, right: -9900, bottom: -9900 },
    };
    let candidate = CandidateForm {
        index: 0,
        style: 0x0040,
        current_pos: ImePoint { x: -10000, y: -10000 },
        area: ImeRect { left: -10000, top: -10000, right: -9900, bottom: -9900 },
    };
    // SAFETY: 以本地結構呼叫 IMM（見上）。
    unsafe {
        let _ = imm_set_composition_window(context, &composition);
        let _ = imm_set_candidate_window(context, &candidate);
    }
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
#[derive(Clone, Copy, PartialEq, Eq)]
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
    #[link_name = "CoCreateFreeThreadedMarshaler"]
    fn co_create_free_threaded_marshaler(
        outer: *mut std::ffi::c_void,
        inner: *mut *mut std::ffi::c_void,
    ) -> i32;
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
                // 中文輸入法配置主語言須為中文：英文配置的
                // ImmIsIME 亦可能回報 true（日誌 layout 0x8090809
                // ime true），只認 ime_layout 會誤判已切好。
                (layout_id() & 0xffff) & 0x3ff == 0x04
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
/// 拼音繞過時是否已解除遊戲視窗的輸入法內容（打字結束要恢復）。
static WE_DISSOCIATED_IME: AtomicBool = AtomicBool::new(false);
/// 拼音掛鈎讀不到候選時降級自家拼音詞庫（本次選定內有效，
/// 打字結束重置，下次選定再試掛鈎）。
static FALLBACK_OWN_PINYIN: AtomicBool = AtomicBool::new(false);
/// TSF 掛鈎是否成功讀到候選（成功後不再計降級次數）。
static HOOK_READ_OK: AtomicBool = AtomicBool::new(false);
/// 組字中但讀不到候選的連續次數（達門檻降級自家詞庫）。
static HOOK_MISSES: AtomicU32 = AtomicU32::new(0);
/// 本次選定已記錄走哪條拼音路（掛鈎／降級，只記一次）。
static ROUTE_LOGGED_FOR: AtomicU32 = AtomicU32::new(0);
static ENGLISH_LOGGED_FOR: AtomicU32 = AtomicU32::new(0);

/// 轉換模式的「母語輸入」位元（IME_CMODE_NATIVE）：清掉時拼音
/// 等輸入法處於英文模式，打出的全是英文字母。
const IME_CMODE_NATIVE: u32 = 0x0001;

/// 上次確保輸入法內容的時間（節流；遊戲可能在非文字欄位時停用
/// 輸入法內容，故打字期間要定期檢查並恢復），與上次已設母語模式
/// 的配置加選擇（只設一次，玩家按 Shift 切英文不會被改回）。
static LAST_ENSURE_TICK: AtomicU64 = AtomicU64::new(0);
/// ensure 釘住的執行緒（0 表示未釘）：多個訊息泵執行緒各有
/// 自己的鍵盤配置，輪流 ensure 令 layout 在中英文間橫跳
/// （Yu 日誌每 200 毫秒交替），只認第一條打字執行緒。
static ENSURE_THREAD: AtomicU32 = AtomicU32::new(0);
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
    #[link_name = "GetCapture"]
    fn get_capture() -> *mut std::ffi::c_void;
}

/// 焦點操作後只記錄滑鼠狀態，絕不干預捕捉：遊戲自己的視角／
/// 互動狀態機持有滑鼠捕捉（mouse look 與 Alt 召喚圓標都靠它），
/// 我們 SetCapture／ReleaseCapture 或補 WM_MOUSEMOVE 都會與它
/// 打架——還原時釋放遊戲視窗的捕捉，視角與 Alt 滑鼠一併卡死
/// （Yu 實機嚴重卡住）。簡化原則：只交還焦點與輸入法，捕捉、
/// 游標與互動模式全歸遊戲自己管。
///
/// # Safety
/// 在遊戲視窗執行緒上呼叫（與 [`ensure_window_focus`] 相同）。
unsafe fn restore_mouse_cursor(game: *mut std::ffi::c_void, captured_before: *mut std::ffi::c_void) {
    // SAFETY: 以遊戲視窗呼叫 user32 查詢函數（見上）。
    unsafe {
        log!(
            "ime mouse state: game {:#x} capture_before {:#x} capture_now {:#x} focus {:#x} foreground {:#x} (no capture intervention)",
            game as usize,
            captured_before as usize,
            get_capture() as usize,
            get_focus() as usize,
            get_foreground_window() as usize
        );
    }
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
/// 首次開啟輸入欄時前台啟用可能失敗（遊戲視窗未就緒、前台鎖定）：
/// 同一選定在首次嘗試後三秒內允許重試，逾時不再搶前台。
static FOCUS_FIRST_TRY_TICK: AtomicU64 = AtomicU64::new(0);
/// 最近見到的遊戲視窗（訊息泵記錄）：打字接管後即使訊息佇列
/// 空著，也能主動確保焦點與輸入法路由，不等下一則訊息。
static LAST_WINDOW: AtomicUsize = AtomicUsize::new(0);
/// 打字結束視角還原的自檢重試：還原只跑一次是間歇卡住的根源
/// ——還原那一刻前台可能短暫不在遊戲（Alt 召喚、覆蓋層、焦點
/// 轉換中），或訊息泵執行緒不是視窗執行緒（GetCapture／
/// ReleaseCapture 是執行緒佇列狀態，錯執行緒呼叫靜默無效），
/// 一次失敗便永遠不還原，視角有時卡、有時不卡（Yu 實機）。
/// 改為排程後由訊息泵在視窗執行緒上自檢重試至成功或逾時。
static VIEW_RESTORE_UNTIL: AtomicU64 = AtomicU64::new(0);
static VIEW_RESTORE_NEXT_TICK: AtomicU64 = AtomicU64::new(0);
static VIEW_RESTORE_ATTEMPTS: AtomicU32 = AtomicU32::new(0);
static VIEW_RESTORE_ALT_WAIT: AtomicBool = AtomicBool::new(false);
const VIEW_RESTORE_WINDOW_MS: u64 = 3000;
const VIEW_RESTORE_RETRY_MS: u64 = 100;

/// 記錄遊戲視窗，供 [`ensure_ime_mode_pump`] 使用。
pub fn note_window(window: HWND) {
    if !window.0.is_null() {
        LAST_WINDOW.store(window.0 as usize, Ordering::Release);
    }
}

/// 最近見到的遊戲視窗（未記錄時為空），供打字結束還原使用。
pub fn last_window() -> HWND {
    HWND(LAST_WINDOW.load(Ordering::Acquire) as *mut std::ffi::c_void)
}

/// 訊息泵每幀呼叫：打字期間主動確保焦點與輸入法路由（內部
/// 節流）。首次開啟輸入欄時遊戲可能未有訊息到達，舊做法只在
/// 訊息到達時確保，焦點永遠不啟用，玩家要點地球鍵來回切換
/// （滑鼠互動令遊戲取得前台）才打到字。
///
/// # Safety
/// 在遊戲視窗執行緒上呼叫（訊息泵所在執行緒）；本函數會核對
/// 執行緒，不符即跳過。
pub unsafe fn ensure_ime_mode_pump() {
    if !typing() {
        return;
    }
    let window: usize = LAST_WINDOW.load(Ordering::Acquire);
    if window == 0 {
        return;
    }
    // SAFETY: 以記錄的遊戲視窗呼叫 user32 查詢（見上）。
    unsafe {
        let owner_thread: u32 =
            get_window_thread_process_id(window as *mut std::ffi::c_void, std::ptr::null_mut());
        if owner_thread == 0 || owner_thread != get_current_thread_id() {
            return;
        }
        ensure_ime_mode(HWND(window as *mut std::ffi::c_void));
    }
}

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
    get_function_provider: usize,
    enum_function_providers: usize,
    get_global_compartment: usize,
    activate_ex: unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32, u32) -> i32,
    get_active_flags: unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> i32,
}

/// IID_ITfThreadMgrEx、IID_ITfSource、IID_ITfUIElementSink 與
/// IID_IUnknown（msctf.h／unknwn.h 固定值）。
const IID_TF_THREAD_MGR_EX: ComGuid =
    com_guid(0x3e90_ade3, 0x7594, 0x4cb0, [0xbb, 0x58, 0x69, 0x62, 0x8f, 0x5f, 0x45, 0x8c]);
const IID_TF_SOURCE: ComGuid =
    com_guid(0x4ea4_8a35, 0x60ae, 0x446f, [0x8f, 0xd6, 0xe6, 0xa8, 0xd8, 0x24, 0x59, 0xf7]);
const IID_TF_UI_ELEMENT_SINK: ComGuid =
    com_guid(0xea1e_a136, 0x19df, 0x11d7, [0xa6, 0xd2, 0x00, 0x06, 0x5b, 0x84, 0x43, 0x5c]);
const IID_UNKNOWN: ComGuid =
    com_guid(0x0000_0000, 0x0000, 0x0000, [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);
/// IID_IMarshal（objidl.h 固定值）：sink 聚合 free-threaded
/// marshaler，跨 apartment 封送不再因 IID 未註冊失敗。
const IID_MARSHAL: ComGuid =
    com_guid(0x0000_0003, 0x0000, 0x0000, [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);

/// TF_TMAE_UIELEMENTENABLEDONLY：以 UI-less 模式啟用 TSF，
/// 輸入法的候選窗等 UI 元素先問 [`UiElementSink`] 是否顯示。
const TF_TMAE_UIELEMENTENABLEDONLY: u32 = 0x0000_0004;

/// ITfSource 的 vtable（只列到要用的方法）。
#[repr(C)]
struct SourceVtbl {
    query_interface: ComQueryInterface,
    add_ref: ComRelease,
    release: ComRelease,
    advise_sink: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *const ComGuid,
        *mut std::ffi::c_void,
        *mut u32,
    ) -> i32,
    unadvise_sink: usize,
}


/// IID_ITfUIElementMgr、IID_ITfCandidateListUIElement 與
/// IID_ITfReadingInformationUIElement（msctf.h 固定值）。
const IID_TF_UI_ELEMENT_MGR: ComGuid =
    com_guid(0xea1e_a135, 0x19df, 0x11d7, [0xa6, 0xd2, 0x00, 0x06, 0x5b, 0x84, 0x43, 0x5c]);
const IID_TF_CANDIDATE_LIST_UI_ELEMENT: ComGuid =
    com_guid(0xea1e_a138, 0x19df, 0x11d7, [0xa6, 0xd2, 0x00, 0x06, 0x5b, 0x84, 0x43, 0x5c]);
const IID_TF_READING_INFO_UI_ELEMENT: ComGuid =
    com_guid(0xea1e_a139, 0x19df, 0x11d7, [0xa6, 0xd2, 0x00, 0x06, 0x5b, 0x84, 0x43, 0x5c]);

/// ITfUIElementMgr 的 vtable：以元素編號取回 UI 元素物件。
#[repr(C)]
struct UiElementMgrVtbl {
    query_interface: ComQueryInterface,
    add_ref: ComRelease,
    release: ComRelease,
    begin_ui_element: usize,
    update_ui_element: usize,
    end_ui_element: usize,
    get_ui_element: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        u32,
        *mut *mut std::ffi::c_void,
    ) -> i32,
    enum_ui_elements: usize,
}

/// ITfUIElement 的 vtable：元素 Begin 時若 pbShow 已被寫成顯示
/// （選定刷新空檔），延後讀取時以 `show(false)` 主動藏回，
/// Update 沒有 pbShow 可補救。
#[repr(C)]
struct UiElementVtbl {
    query_interface: ComQueryInterface,
    add_ref: ComRelease,
    release: ComRelease,
    get_description: usize,
    get_guid: usize,
    show: unsafe extern "system" fn(*mut std::ffi::c_void, i32) -> i32,
    is_shown: usize,
}

/// ITfCandidateListUIElement 的 vtable（繼承 ITfUIElement 的
/// GetDescription／GetGUID 在前）：讀系統輸入法算好的候選。
#[repr(C)]
struct CandidateListVtbl {
    query_interface: ComQueryInterface,
    add_ref: ComRelease,
    release: ComRelease,
    get_description: usize,
    get_guid: usize,
    // ITfUIElement::Show／IsShown（msctf.h）：漏列會令其後每個
    // 方法槽位錯位兩格，GetDocumentMgr 把指標寫入 u32 變數
    // 造成堆疊損壞崩潰（Yu 實機點擊搜尋崩潰根因）。
    show: usize,
    is_shown: usize,
    get_updated_flags: usize,
    get_document_mgr: usize,
    get_count: unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> i32,
    get_selection: unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> i32,
    get_string:
        unsafe extern "system" fn(*mut std::ffi::c_void, u32, *mut *mut u16) -> i32,
    get_page_index: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut u32,
        u32,
        *mut u32,
    ) -> i32,
    set_page_index: usize,
    get_current_page: unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> i32,
}

/// ITfReadingInformationUIElement 的 vtable：讀組字拼音串。
#[repr(C)]
struct ReadingInfoVtbl {
    query_interface: ComQueryInterface,
    add_ref: ComRelease,
    release: ComRelease,
    get_description: usize,
    get_guid: usize,
    show: usize,
    is_shown: usize,
    get_updated_flags: usize,
    get_document_mgr: usize,
    get_string:
        unsafe extern "system" fn(*mut std::ffi::c_void, *mut *mut u16) -> i32,
}

/// 讀 BSTR 內容並釋放（BSTR 長度前綴在指標前四位元組，單位
/// 為位元組）；空指標返回空字串。
///
/// # Safety
/// `text` 須為 TSF 返回的 BSTR 或空。
unsafe fn take_bstr(text: *mut u16) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: BSTR 約定（見上）；讀完以 SysFreeString 釋放。
    unsafe {
        let bytes: u32 = *((text as *const u8).sub(4) as *const u32);
        if bytes > 512 || bytes % 2 != 0 {
            // 長度不合理：不是有效 BSTR，不讀內容只釋放，防崩潰。
            sys_free_string(text);
            return String::new();
        }
        let units: usize = bytes as usize / 2;
        let value: String =
            String::from_utf16_lossy(std::slice::from_raw_parts(text, units));
        sys_free_string(text);
        value
    }
}

/// 最近同步的組字串與候選（組字與候選是兩個 UI 元素，分別更新，
/// 各自更新時與另一半合併同步到頁面）。
static HOOK_COMPOSE: Mutex<String> = Mutex::new(String::new());
static HOOK_CANDIDATES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 以元素編號讀系統候選／組字並同步到自家候選列（TSF UI-less
/// 掛鈎）：Begin／UpdateUIElement 時呼叫，系統窗不畫（pbShow=0），
/// 候選改在車機橫條大字顯示。讀到候選即標記掛鈎成功。
///
/// # Safety
/// 由 TSF 在遊戲視窗執行緒上呼叫（sink 回呼約定）。
unsafe fn read_ui_element(element_id: u32) {
    let manager: usize = UI_THREAD_MGR.load(Ordering::Acquire);
    if manager == 0 {
        return;
    }
    // SAFETY: manager 為 install_uiless_sink 保持存活的 TSF 物件；
    // 取回的元素與介面用後釋放（見上）。
    unsafe {
        let manager: *mut std::ffi::c_void = manager as *mut std::ffi::c_void;
        let mgr_vtbl: *const ThreadMgrVtbl =
            *(manager as *const *const ThreadMgrVtbl);
        if mgr_vtbl.is_null() {
            return;
        }
        let mut element_mgr: *mut std::ffi::c_void = std::ptr::null_mut();
        let hr: i32 = ((*mgr_vtbl).query_interface)(
            manager,
            &IID_TF_UI_ELEMENT_MGR,
            &mut element_mgr,
        );
        if hr < 0 || element_mgr.is_null() {
            return;
        }
        let em_vtbl: *const UiElementMgrVtbl =
            *(element_mgr as *const *const UiElementMgrVtbl);
        if em_vtbl.is_null() {
            release_com(element_mgr);
            return;
        }
        let mut element: *mut std::ffi::c_void = std::ptr::null_mut();
        let hr: i32 = ((*em_vtbl).get_ui_element)(element_mgr, element_id, &mut element);
        release_com(element_mgr);
        if hr < 0 || element.is_null() {
            return;
        }
        let elem_vtbl: *const ThreadMgrVtbl =
            *(element as *const *const ThreadMgrVtbl);
        if elem_vtbl.is_null() {
            release_com(element);
            return;
        }
        // 主動藏回系統條：Begin 可能在選定刷新空檔拿到顯示，
        // 其後 Update 無 pbShow；每次延後讀取先 Show(false)，
        // 系統條穩定不出現，自家橫條照常同步。
        if hide_system_ui() {
            let ui_vtbl: *const UiElementVtbl =
                *(element as *const *const UiElementVtbl);
            if !ui_vtbl.is_null() {
                let _ = ((*ui_vtbl).show)(element, 0);
            }
        }
        // 候選清單元素：讀目前頁頭六個候選（編號與系統頁一致，
        // 數字鍵選字對應不變）。
        let mut candidate_list: *mut std::ffi::c_void = std::ptr::null_mut();
        let hr: i32 = ((*elem_vtbl).query_interface)(
            element,
            &IID_TF_CANDIDATE_LIST_UI_ELEMENT,
            &mut candidate_list,
        );
        if hr >= 0 && !candidate_list.is_null() {
            let list_vtbl: *const CandidateListVtbl =
                *(candidate_list as *const *const CandidateListVtbl);
            let mut count: u32 = 0;
            let mut page: u32 = 0;
            let mut page_count: u32 = 0;
            let _ = ((*list_vtbl).get_count)(candidate_list, &mut count);
            let _ = ((*list_vtbl).get_current_page)(candidate_list, &mut page);
            let _ = ((*list_vtbl).get_page_index)(
                candidate_list,
                std::ptr::null_mut(),
                0,
                &mut page_count,
            );
            let mut starts: Vec<u32> = vec![0; page_count.min(64) as usize];
            if !starts.is_empty() {
                let _ = ((*list_vtbl).get_page_index)(
                    candidate_list,
                    starts.as_mut_ptr(),
                    starts.len() as u32,
                    &mut page_count,
                );
            }
            if count > 4096 || page > 1024 {
                release_com(candidate_list);
                release_com(element);
                return;
            }
            let start: u32 = starts.get(page as usize).copied().unwrap_or(0).min(count);
            let end: u32 = starts
                .get(page as usize + 1)
                .copied()
                .unwrap_or(count)
                .min(start + 6)
                .min(count);
            let mut candidates: Vec<String> = Vec::new();
            for index in start..end {
                let mut text: *mut u16 = std::ptr::null_mut();
                if ((*list_vtbl).get_string)(candidate_list, index, &mut text) >= 0 {
                    let value: String = take_bstr(text);
                    if !value.is_empty() {
                        candidates.push(value);
                    }
                }
            }
            release_com(candidate_list);
            if !candidates.is_empty() {
                if !HOOK_READ_OK.swap(true, Ordering::AcqRel) {
                    log!(
                        "ime hook: tsf candidates read ok ({} candidates, system strip hidden)",
                        candidates.len()
                    );
                }
                HOOK_MISSES.store(0, Ordering::Release);
                let compose: String = HOOK_COMPOSE
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                *HOOK_CANDIDATES
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    candidates.clone();
                push_ime_sync(&compose, &candidates);
            }
            release_com(element);
            return;
        }
        // 組字（reading）元素：讀拼音組字串，與已讀候選合併同步。
        let mut reading: *mut std::ffi::c_void = std::ptr::null_mut();
        let hr: i32 = ((*elem_vtbl).query_interface)(
            element,
            &IID_TF_READING_INFO_UI_ELEMENT,
            &mut reading,
        );
        if hr >= 0 && !reading.is_null() {
            let reading_vtbl: *const ReadingInfoVtbl =
                *(reading as *const *const ReadingInfoVtbl);
            let mut text: *mut u16 = std::ptr::null_mut();
            if ((*reading_vtbl).get_string)(reading, &mut text) >= 0 {
                let compose: String = take_bstr(text);
                let candidates: Vec<String> = HOOK_CANDIDATES
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                *HOOK_COMPOSE
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    compose.clone();
                push_ime_sync(&compose, &candidates);
            }
            release_com(reading);
        }
        release_com(element);
    }
}

/// 系統候選元素結束：清掉自家候選列同步。
fn clear_hook_sync() {
    HOOK_COMPOSE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
    HOOK_CANDIDATES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
    push_ime_sync("", &[]);
}

/// ITfUIElementSink 的 vtable：輸入法要顯示候選窗等 UI 元素時
/// 先呼叫 `begin_ui_element`，`pb_show` 寫 0 即不畫系統窗，
/// 選字改看車機自家候選列（編號與數字鍵選字照常，組字與
/// 上字不受影響）。
#[repr(C)]
struct UiElementSinkVtbl {
    query_interface: ComQueryInterface,
    add_ref: ComRelease,
    release: ComRelease,
    begin_ui_element:
        unsafe extern "system" fn(*mut std::ffi::c_void, u32, *mut i32) -> i32,
    update_ui_element: unsafe extern "system" fn(*mut std::ffi::c_void, u32) -> i32,
    end_ui_element: unsafe extern "system" fn(*mut std::ffi::c_void, u32) -> i32,
}

// SAFETY: vtable 全是函數指標，跨執行緒唯讀共用安全。
unsafe impl Sync for UiElementSinkVtbl {}

#[repr(C)]
struct UiElementSink {
    vtbl: *const UiElementSinkVtbl,
    refs: AtomicU32,
    /// 聚合的 free-threaded marshaler 內層物件（0 表示未建立）。
    marshal: AtomicUsize,
}

// SAFETY: 物件只經 COM 呼叫存取，引用計數為原子操作。
unsafe impl Sync for UiElementSink {}

/// 已記錄過幾次隱藏系統候選窗（只記頭幾次，免日誌洗版）。
static UI_HIDDEN_LOGGED: AtomicU32 = AtomicU32::new(0);
/// 待讀的 UI 元素佇列（候選與 reading 各自排隊，不互相覆蓋）：
/// Begin／Update 回呼內不直接讀候選（在 TSF 回呼內重入
/// GetUIElement 會令 textinputframework 寫入空結構崩潰，
/// Yu 日誌 access violation writing 0x4），只記錄編號，
/// 由 ensure 在打字執行緒上延後讀取。
static PENDING_UI_ELEMENTS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// 現存 UI 元素編號（候選清單與組字 reading 是兩個元素）：
/// 任一元素 End 只移除自己，全部結束才清自家候選列。舊做法
/// 單槽待讀加任一 End 全清，reading 更新覆蓋候選待讀、或
/// reading End 清掉候選，組字有而候選列空白（Yu 截圖 ouka）。
static ACTIVE_UI_ELEMENTS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn queue_ui_element(element_id: u32) {
    {
        let mut active = ACTIVE_UI_ELEMENTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !active.contains(&element_id) {
            active.push(element_id);
        }
    }
    let mut pending = PENDING_UI_ELEMENTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !pending.contains(&element_id) && pending.len() < 8 {
        pending.push(element_id);
    }
}

/// # Safety
/// 由 TSF 以 COM 約定呼叫；`object` 為 [`UiElementSink`]。
unsafe extern "system" fn ui_sink_query_interface(
    object: *mut std::ffi::c_void,
    iid: *const ComGuid,
    out: *mut *mut std::ffi::c_void,
) -> i32 {
    if object.is_null() || iid.is_null() || out.is_null() {
        return -2147467261; // E_POINTER
    }
    // SAFETY: 呼叫者的約定（見上）；iid 指向有效 GUID。
    unsafe {
        if *iid == IID_MARSHAL {
            let sink: &UiElementSink = &*(object as *const UiElementSink);
            let inner: usize = sink.marshal.load(Ordering::Acquire);
            if inner != 0 {
                let inner_object: *mut std::ffi::c_void = inner as *mut std::ffi::c_void;
                let vtbl: *const UiElementSinkVtbl =
                    *(inner_object as *const *const UiElementSinkVtbl);
                return ((*vtbl).query_interface)(inner_object, iid, out);
            }
        }
        if *iid == IID_UNKNOWN || *iid == IID_TF_UI_ELEMENT_SINK {
            *out = object;
            let sink: &UiElementSink = &*(object as *const UiElementSink);
            sink.refs.fetch_add(1, Ordering::AcqRel);
            return 0; // S_OK
        }
        *out = std::ptr::null_mut();
        -2147467262 // E_NOINTERFACE
    }
}

/// # Safety
/// 與 [`ui_sink_query_interface`] 相同。
unsafe extern "system" fn ui_sink_add_ref(object: *mut std::ffi::c_void) -> u32 {
    if object.is_null() {
        return 0;
    }
    // SAFETY: 呼叫者的約定（見上）。
    unsafe {
        let sink: &UiElementSink = &*(object as *const UiElementSink);
        sink.refs.fetch_add(1, Ordering::AcqRel) + 1
    }
}

/// # Safety
/// 與 [`ui_sink_query_interface`] 相同；物件為靜態洩漏，
/// 引用歸零亦不釋放，免 TSF 之後再呼叫已釋放物件。
unsafe extern "system" fn ui_sink_release(object: *mut std::ffi::c_void) -> u32 {
    if object.is_null() {
        return 0;
    }
    // SAFETY: 呼叫者的約定（見上）。
    unsafe {
        let sink: &UiElementSink = &*(object as *const UiElementSink);
        let previous: u32 = sink.refs.fetch_sub(1, Ordering::AcqRel);
        if previous == 0 {
            sink.refs.fetch_add(1, Ordering::AcqRel);
            0
        } else {
            previous - 1
        }
    }
}

/// # Safety
/// 由 TSF 呼叫；`pb_show` 為有效 BOOL 指標或空。
unsafe extern "system" fn ui_sink_begin(
    _object: *mut std::ffi::c_void,
    element_id: u32,
    pb_show: *mut i32,
) -> i32 {
    if !pb_show.is_null() {
        // 打字期間不畫系統候選窗（候選經掛鈎同步到車機自家
        // 候選列）；非打字期間（遊戲原生欄位）照常顯示。
        let hide: bool = hide_system_ui();
        // SAFETY: 呼叫者的約定（見上）。
        unsafe { *pb_show = if hide { 0 } else { 1 } };
        if UI_HIDDEN_LOGGED.fetch_add(1, Ordering::AcqRel) < 10 {
            log!("ime ui-less: BeginUIElement hide={}", hide);
        }
        if hide {
            queue_ui_element(element_id);
        }
    }
    0 // S_OK
}

/// # Safety
/// 由 TSF 呼叫；打字期間讀更新後的候選／組字同步到自家列。
unsafe extern "system" fn ui_sink_update(
    _object: *mut std::ffi::c_void,
    element_id: u32,
) -> i32 {
    if hide_system_ui() {
        queue_ui_element(element_id);
    }
    0 // S_OK
}

/// # Safety
/// 由 TSF 呼叫；打字期間清掉自家候選列同步。
unsafe extern "system" fn ui_sink_end(
    _object: *mut std::ffi::c_void,
    element_id: u32,
) -> i32 {
    let all_ended: bool = {
        let mut active = ACTIVE_UI_ELEMENTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        active.retain(|id| *id != element_id);
        active.is_empty()
    };
    PENDING_UI_ELEMENTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|id| *id != element_id);
    if all_ended && hide_system_ui() {
        clear_hook_sync();
    }
    0 // S_OK
}

static UI_ELEMENT_SINK_VTBL: UiElementSinkVtbl = UiElementSinkVtbl {
    query_interface: ui_sink_query_interface,
    add_ref: ui_sink_add_ref,
    release: ui_sink_release,
    begin_ui_element: ui_sink_begin,
    update_ui_element: ui_sink_update,
    end_ui_element: ui_sink_end,
};

/// UI-less sink 是否已安裝（只裝一次），與保持存活的 TSF
/// 物件指標（永不釋放／停用，免輸入法被停用）。
static UI_SINK_INSTALLED: AtomicBool = AtomicBool::new(false);
/// sink 安裝所在執行緒：TSF 狀態屬執行緒，打字結束還原會重置
/// ensure 釘住執行緒，下次選定可能落在另一條訊息泵執行緒；
/// 只裝一次的舊做法令新執行緒無 sink，系統條回來。換執行緒
/// 必須重掛。
static UI_SINK_THREAD: AtomicU32 = AtomicU32::new(0);
/// AdviseSink 是否失敗（失敗即降級自家詞庫，並節流重試）。
static UI_SINK_FAILED: AtomicBool = AtomicBool::new(false);
static UI_SINK_RETRY_TICK: AtomicU64 = AtomicU64::new(0);
#[allow(dead_code)]
static UI_THREAD_MGR: AtomicUsize = AtomicUsize::new(0);
#[allow(dead_code)]
static UI_SOURCE: AtomicUsize = AtomicUsize::new(0);
#[allow(dead_code)]
static UI_SINK_COOKIE: AtomicU32 = AtomicU32::new(0);

/// 安裝 TSF UI-less sink（只裝一次）：以
/// `TF_TMAE_UIELEMENTENABLEDONLY` 啟用本執行緒 TSF，再經
/// `ITfSource::AdviseSink` 掛上 [`UiElementSink`]，輸入法
/// 顯示候選窗前先問我們，打字期間一律不畫系統窗。
/// 啟用旗標為疊加式，遊戲執行緒已被輸入法啟用亦可再加；
/// 失敗只記日誌，另有移出畫面與 WM_IME_SETCONTEXT 兩層降級。
///
/// # Safety
/// 在遊戲視窗執行緒上呼叫（TSF 狀態屬於該執行緒）。
unsafe fn install_uiless_sink() {
    let thread: u32 = get_current_thread_id();
    if UI_SINK_INSTALLED.load(Ordering::Acquire)
        && UI_SINK_THREAD.load(Ordering::Acquire) == thread
        && !UI_SINK_FAILED.load(Ordering::Acquire)
    {
        return;
    }
    if UI_SINK_THREAD.load(Ordering::Acquire) != thread {
        // 換執行緒重掛：舊執行緒的 sink 管不到本執行緒組字。
        UI_SINK_INSTALLED.store(false, Ordering::Release);
        UI_SINK_FAILED.store(false, Ordering::Release);
        UI_SINK_RETRY_TICK.store(0, Ordering::Release);
        UI_SINK_THREAD.store(thread, Ordering::Release);
        log!("ime ui-less: reinstalling sink on thread {}", thread);
    }
    // 失敗重試節流五秒，免每幀重建 TSF 物件洗日誌。
    let now: u64 = tick_ms();
    if UI_SINK_FAILED.load(Ordering::Acquire)
        && now.saturating_sub(UI_SINK_RETRY_TICK.load(Ordering::Acquire)) < 5000
    {
        return;
    }
    UI_SINK_RETRY_TICK.store(now, Ordering::Release);
    UI_SINK_INSTALLED.store(true, Ordering::Release);
    UI_SINK_FAILED.store(false, Ordering::Release);
    // SAFETY: 本執行緒上建立 TSF 物件並掛 sink（見上）；物件
    // 指標存入靜態變數保持存活，sink 物件洩漏不釋放。
    unsafe {
        let mut manager: *mut std::ffi::c_void = std::ptr::null_mut();
        // CLSCTX_INPROC_SERVER = 1。
        let mut hr: i32 = co_create_instance(
            &CLSID_TF_THREAD_MGR,
            std::ptr::null_mut(),
            1,
            &IID_TF_THREAD_MGR_EX,
            &mut manager,
        );
        if hr == -2147221008 {
            // CO_E_NOTINITIALIZED：先初始化 COM 再試。
            let _ = co_initialize_ex(std::ptr::null_mut(), 2);
            hr = co_create_instance(
                &CLSID_TF_THREAD_MGR,
                std::ptr::null_mut(),
                1,
                &IID_TF_THREAD_MGR_EX,
                &mut manager,
            );
        }
        if hr < 0 || manager.is_null() {
            log!("ime ui-less: create thread mgr failed hr {:#010x}", hr as u32);
            // 失敗不鎖死：下次 ensure 再試（COM 可能稍後才就緒）。
            UI_SINK_FAILED.store(true, Ordering::Release);
            return;
        }
        UI_THREAD_MGR.store(manager as usize, Ordering::Release);
        let vtbl: *const ThreadMgrVtbl = *(manager as *const *const ThreadMgrVtbl);
        let mut client_id: u32 = 0;
        hr = ((*vtbl).activate_ex)(manager, &mut client_id, TF_TMAE_UIELEMENTENABLEDONLY);
        let mut active_flags: u32 = 0;
        let flags_hr: i32 = ((*vtbl).get_active_flags)(manager, &mut active_flags);
        log!(
            "ime ui-less: ActivateEx hr {:#010x} client {} thread {} activeFlags {:#x} flagsHr {:#010x}",
            hr as u32,
            client_id,
            get_current_thread_id(),
            active_flags,
            flags_hr as u32
        );
        let mut source: *mut std::ffi::c_void = std::ptr::null_mut();
        hr = ((*vtbl).query_interface)(manager, &IID_TF_SOURCE, &mut source);
        if hr < 0 || source.is_null() {
            log!("ime ui-less: query ITfSource failed hr {:#010x}", hr as u32);
            UI_SINK_FAILED.store(true, Ordering::Release);
            return;
        }
        UI_SOURCE.store(source as usize, Ordering::Release);
        let sink: *mut UiElementSink = Box::into_raw(Box::new(UiElementSink {
            vtbl: &UI_ELEMENT_SINK_VTBL,
            refs: AtomicU32::new(1),
            marshal: AtomicUsize::new(0),
        }));
        // 聚合 free-threaded marshaler：遊戲執行緒 apartment 與
        // TSF 物件不一致時，AdviseSink 封送 sink 會因
        // IID_ITfUIElementSink 未註冊封送器回 REGDB_E_IIDNOTREG
        // (0x80040155，Yu 日誌實證，GUID 本身正確）；FTM 令
        // sink 可跨 apartment 直接呼叫。
        let mut marshal: *mut std::ffi::c_void = std::ptr::null_mut();
        let marshal_hr: i32 =
            co_create_free_threaded_marshaler(sink as *mut std::ffi::c_void, &mut marshal);
        if marshal_hr >= 0 && !marshal.is_null() {
            (*sink).marshal.store(marshal as usize, Ordering::Release);
        }
        log!(
            "ime ui-less: free-threaded marshaler hr {:#010x}",
            marshal_hr as u32
        );
        let source_vtbl: *const SourceVtbl = *(source as *const *const SourceVtbl);
        let mut cookie: u32 = 0;
        hr = ((*source_vtbl).advise_sink)(
            source,
            &IID_TF_UI_ELEMENT_SINK,
            sink as *mut std::ffi::c_void,
            &mut cookie,
        );
        UI_SINK_COOKIE.store(cookie, Ordering::Release);
        log!(
            "ime ui-less: AdviseSink hr {:#010x} cookie {}",
            hr as u32,
            cookie
        );
        if hr < 0 {
            // sink 未掛上：標記失敗，ensure 即降級自家詞庫，
            // 不再等組字讀不到候選才降級；五秒後節流重試。
            UI_SINK_FAILED.store(true, Ordering::Release);
        }
    }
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
            // 每個選定只啟用一次，但首次開啟時啟用可能失敗：
            // 同一選定首次嘗試後三秒內允許重試，逾時不再搶。
            let now: u64 = tick_ms();
            if FOCUS_ACTIVATED_FOR.load(Ordering::Acquire) == selected
                && now.saturating_sub(FOCUS_FIRST_TRY_TICK.load(Ordering::Acquire)) >= 3000
            {
                return;
            }
            if FOCUS_ACTIVATED_FOR.load(Ordering::Acquire) != selected {
                FOCUS_FIRST_TRY_TICK.store(now, Ordering::Release);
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
            let captured_before: *mut std::ffi::c_void = get_capture();
            let _ = set_foreground_window(root);
            let _ = bring_window_to_top(root);
            let _ = set_focus(game);
            if attached {
                let _ = attach_thread_input(current_thread, foreground_thread, 0);
            }
            restore_mouse_cursor(game, captured_before);
            if now == FOCUS_FIRST_TRY_TICK.load(Ordering::Acquire) {
                log!(
                    "ime focus: foreground {:#x} was not the game, activated game window {:#x}",
                    foreground as usize,
                    root as usize
                );
            }
            return;
        }
        let focus: *mut std::ffi::c_void = get_focus();
        let focus_in_game: bool = !focus.is_null()
            && (focus == game || get_ancestor(focus, 2) == root);
        if !focus_in_game {
            let captured_before: *mut std::ffi::c_void = get_capture();
            let _ = set_focus(game);
            restore_mouse_cursor(game, captured_before);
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
                    let captured_before: *mut std::ffi::c_void = get_capture();
                    let _ = set_focus(std::ptr::null_mut());
                    let _ = set_focus(game);
                    restore_mouse_cursor(game, captured_before);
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
    // 重新打字即取消未完成的視角還原重試，免得與打字焦點
    // 確保互相拉扯（連續多輪打字一致性的前提）。
    VIEW_RESTORE_UNTIL.store(0, Ordering::Release);
    // 釘住第一條打字執行緒：其他訊息泵執行緒的配置不同，
    // 輪流 ensure 會令 layout 中英文橫跳、native 反覆重設。
    let thread: u32 = get_current_thread_id();
    if ENSURE_THREAD.load(Ordering::Acquire) == 0 {
        ENSURE_THREAD.store(thread, Ordering::Release);
    } else if ENSURE_THREAD.load(Ordering::Acquire) != thread {
        return;
    }
    // TSF 掛鈎已停用（Yu 拍板自家詞庫）：不再安裝 UI-less
    // sink、不讀系統候選，減少狀態干預；系統條靠解除輸入法
    // 內容令其無從出現（拼音／英文分支）。
    UI_HIDE_UNTIL.store(tick_ms().saturating_add(3000), Ordering::Release);
    let now: u64 = tick_ms();
    if now.saturating_sub(LAST_ENSURE_TICK.load(Ordering::Acquire)) < 200 {
        return;
    }
    LAST_ENSURE_TICK.store(now, Ordering::Release);
    // 頁面鍵盤英文：解除遊戲視窗輸入法內容，系統拼音無從組字，
    // 字母逐鍵上欄位（見 `feed_ime`）；切回中文時下方正常路徑
    // 會重新掛上內容、拼音掛鈎照常。每次 ensure 都核對內容，
    // 中英來回切換不殘留。
    if english_keyboard() {
        // SAFETY: 遊戲視窗執行緒上呼叫（呼叫者的約定）。
        unsafe {
            ensure_window_focus(window, false);
            let context = ImmGetContext(window);
            if !context.0.is_null() {
                let _ = ImmReleaseContext(window, context);
                let _ = imm_associate_context(window, std::ptr::null_mut());
                WE_DISSOCIATED_IME.store(true, Ordering::Release);
                if ENGLISH_LOGGED_FOR.load(Ordering::Acquire) != selection() {
                    ENGLISH_LOGGED_FOR.store(selection(), Ordering::Release);
                    log!("ime route: english keyboard, system ime bypassed");
                }
            }
        }
        return;
    }
    // 拼音降級自家詞庫時才繞過系統輸入法（見 `feed_ime`）：
    // 解除遊戲視窗的輸入法內容，系統組字窗無從出現；打字結束
    // 由 `release_ime` 恢復預設內容。只解除一次。
    // SAFETY: 遊戲視窗執行緒上讀本執行緒配置（呼叫者的約定）。
    if pinyin_route(ime_choice(), unsafe { layout_id() }) {
        // SAFETY: 遊戲視窗執行緒上呼叫（呼叫者的約定）。
        unsafe {
            ensure_window_focus(window, false);
            if !WE_DISSOCIATED_IME.swap(true, Ordering::AcqRel) {
                let _ = imm_associate_context(window, std::ptr::null_mut());
                log!("ime route: own pinyin dictionary, system ime bypassed (hook disabled)");
            }
        }
        return;
    }
    // SAFETY: 以遊戲視窗呼叫 IMM 函數；取得的輸入法內容在返回
    // 前釋放（見上）。
    unsafe {
        // 非拼音輸入法（倉頡／注音等）維持系統路徑；TSF 掛鈎
        // 已停用，不安裝 sink。
        // 先切到玩家在 companion 選定的輸入法，再確保它打開並
        // 處於母語模式；玩家不用在遊戲內按 Win+空白切換。
        let choice: InputMethodChoice = activate_chosen_ime();
        let layout: usize = layout_id();
        let route: bool = pinyin_route(choice, layout);
        if ROUTE_LOGGED_FOR.load(Ordering::Acquire) != selection() {
            ROUTE_LOGGED_FOR.store(selection(), Ordering::Release);
            log!(
                "ime route: choice {:?} layout {:#x} pinyin_route {} sink_failed {}",
                choice,
                layout,
                route,
                UI_SINK_FAILED.load(Ordering::Acquire)
            );
        }
        // AdviseSink 失敗即降級自家詞庫：sink 未掛上，系統條
        // 不藏、候選讀不到，不等組字連續讀空才降級。
        if route
            && UI_SINK_FAILED.load(Ordering::Acquire)
            && !FALLBACK_OWN_PINYIN.swap(true, Ordering::AcqRel)
        {
            log!("ime route: AdviseSink failed, falling back to own pinyin dictionary");
            ensure_window_focus(window, false);
            if !WE_DISSOCIATED_IME.swap(true, Ordering::AcqRel) {
                let _ = imm_associate_context(window, std::ptr::null_mut());
                log!("ime route: own pinyin dictionary, system ime bypassed (hook disabled)");
            }
            return;
        }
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
        // 降級層：不支援 UIElement 的輸入法仍自己畫窗，把
        // 系統組字／候選窗移出畫面，免遮遊戲左上角。
        hide_system_ime_windows(context);
        imm_set_open_status(context, 1);
        // 母語模式缺失即補設（配置橫跳時亦然），日誌只記
        // 每個選定第一次，免 layout 交替洗版。
        let mut conversion: u32 = 0;
        let mut sentence: u32 = 0;
        let conversion_known: bool =
            imm_get_conversion_status(context, &mut conversion, &mut sentence) != 0;
        if conversion_known && conversion & IME_CMODE_NATIVE == 0 {
            imm_set_conversion_status(context, conversion | IME_CMODE_NATIVE, sentence);
        }
        let native_key: usize = selection() as usize ^ ((choice as usize) << 56);
        if NATIVE_SET_FOR.load(Ordering::Acquire) != native_key {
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

/// 打字結束恢復視角控制（簡化版）：只交還鍵盤焦點，絕不干預
/// 滑鼠捕捉、游標或補滑鼠訊息。遊戲自己的視角／互動狀態機
/// 持有捕捉，先前還原時 ReleaseCapture 釋放遊戲視窗的捕捉，
/// 視角與 Alt 召喚滑鼠一併嚴重卡死（Yu 實機）；捕捉歸遊戲管，
/// 我們不碰，它便自行恢復。
///
/// # Safety
/// 與 [`feed_ime`] 相同（遊戲視窗執行緒上呼叫）。
unsafe fn restore_view_control(window: HWND) -> bool {
    let game: *mut std::ffi::c_void = window.0;
    if game.is_null() {
        return false;
    }
    // SAFETY: 以遊戲視窗呼叫 user32 焦點與捕捉函數（見上）。
    unsafe {
        // 捕捉與焦點是執行緒佇列狀態：不在視窗執行緒上呼叫
        // GetCapture／ReleaseCapture／SetFocus 靜默無效，還原
        // 看似跑了其實甚麼都沒做——訊息泵哪條執行緒先跑到
        // 還原分支便決定成敗，正是間歇卡住的競態。錯執行緒
        // 直接回報未完成，等視窗執行緒的訊息泵重試。
        let owner_thread: u32 =
            get_window_thread_process_id(game, std::ptr::null_mut());
        if owner_thread == 0 || owner_thread != get_current_thread_id() {
            return false;
        }
        let root: *mut std::ffi::c_void = {
            let ancestor: *mut std::ffi::c_void = get_ancestor(game, 2);
            if ancestor.is_null() { game } else { ancestor }
        };
        // 前台短暫不在遊戲（Alt 召喚、覆蓋層、焦點轉換中）時
        // 不搶前台、亦不算還原完成：回報未完成由重試排程在
        // 寬限內再試，前台回來即還原。舊做法在此直接放棄且
        // 永不重試，視角便間歇卡住。
        // Alt 仍按住（玩家正召喚滑鼠）時不還原：此刻交回
        // 視角狀態機會與 Alt 互動模式打架，鬆開後狀態殘留
        // 卡住。等 Alt 鬆開再還原，寬限由排程自動延長。
        let mut keyboard_state = [0u8; 256];
        let alt_down: bool = GetKeyboardState(&mut keyboard_state).is_ok()
            && keyboard_state[VK_MENU.0 as usize] & 0x80 != 0;
        VIEW_RESTORE_ALT_WAIT.store(alt_down, Ordering::Release);
        if alt_down {
            log!(
                "ime view restore step: waiting alt release, foreground {:#x} root {:#x} focus {:#x} capture {:#x}",
                get_foreground_window() as usize,
                root as usize,
                get_focus() as usize,
                get_capture() as usize
            );
            return false;
        }
        if get_foreground_window() != root {
            log!(
                "ime view restore step: foreground {:#x} is not game root {:#x}, focus {:#x} capture {:#x}, retrying",
                get_foreground_window() as usize,
                root as usize,
                get_focus() as usize,
                get_capture() as usize
            );
            return false;
        }
        let focus: *mut std::ffi::c_void = get_focus();
        if focus.is_null() || get_ancestor(focus, 2) != root {
            let _ = set_focus(game);
        }
        // 絕不 ReleaseCapture／SetCapture：捕捉是遊戲視角與
        // Alt 互動狀態機的命脈，釋放它正是嚴重卡死的根源。
        // 只記錄狀態供日誌判讀，每步可見。
        let capture: *mut std::ffi::c_void = get_capture();
        let focus_after: *mut std::ffi::c_void = get_focus();
        let focus_ok: bool = !focus_after.is_null()
            && get_ancestor(focus_after, 2) == root;
        log!(
            "ime view restore step: foreground {:#x} root {:#x} focus {:#x} focus_ok {} capture {:#x} alt_down {} (capture untouched)",
            get_foreground_window() as usize,
            root as usize,
            focus_after as usize,
            focus_ok,
            capture as usize,
            alt_down
        );
        focus_ok
    }
}

/// 排程打字結束視角還原並立即試一次：未達標由訊息泵在寬限內
/// 自檢重試（見 [`restore_view_pending_pump`]），不再一次定生死。
///
/// # Safety
/// 與 [`feed_ime`] 相同（遊戲視窗執行緒上呼叫最佳；錯執行緒
/// 呼叫只排程，實際還原等視窗執行緒的訊息泵）。
unsafe fn schedule_view_restore(window: HWND) {
    let now: u64 = tick_ms();
    VIEW_RESTORE_UNTIL.store(now.saturating_add(VIEW_RESTORE_WINDOW_MS), Ordering::Release);
    VIEW_RESTORE_NEXT_TICK.store(now, Ordering::Release);
    VIEW_RESTORE_ATTEMPTS.store(0, Ordering::Release);
    // SAFETY: 呼叫者的約定（見上）。
    unsafe { restore_view_pending_pump() };
    let _ = window;
}

/// 訊息泵每幀呼叫（非打字期間）：視角還原自檢重試。成功即
/// 停並記日誌；寬限內每 100 毫秒在視窗執行緒上重試；逾時
/// 停並記日誌狀態，供判讀（前台不在遊戲多為玩家已切走，
/// 不搶前台）。
///
/// # Safety
/// 訊息泵所在執行緒呼叫；執行緒不符由還原函數自行回報未
/// 完成，不誤動其他執行緒的捕捉／焦點。
pub unsafe fn restore_view_pending_pump() {
    let until: u64 = VIEW_RESTORE_UNTIL.load(Ordering::Acquire);
    if until == 0 {
        return;
    }
    let now: u64 = tick_ms();
    if now < VIEW_RESTORE_NEXT_TICK.load(Ordering::Acquire) {
        return;
    }
    let window: HWND = last_window();
    if window.0.is_null() {
        VIEW_RESTORE_UNTIL.store(0, Ordering::Release);
        return;
    }
    VIEW_RESTORE_NEXT_TICK.store(now.saturating_add(VIEW_RESTORE_RETRY_MS), Ordering::Release);
    let attempts: u32 = VIEW_RESTORE_ATTEMPTS.fetch_add(1, Ordering::AcqRel) + 1;
    // SAFETY: 訊息泵所在執行緒（見上）。
    let done: bool = unsafe { restore_view_control(window) };
    if done {
        VIEW_RESTORE_UNTIL.store(0, Ordering::Release);
        log!("ime view restore: ok after {} attempt(s)", attempts);
        return;
    }
    if VIEW_RESTORE_ALT_WAIT.load(Ordering::Acquire) {
        // Alt 未鬆開不算逾時：延長寬限，等鬆開後完成還原。
        VIEW_RESTORE_UNTIL.store(now.saturating_add(1000), Ordering::Release);
        return;
    }
    if now >= until {
        VIEW_RESTORE_UNTIL.store(0, Ordering::Release);
        log!(
            "ime view restore: gave up after {} attempt(s), foreground or focus not the game",
            attempts
        );
    }
}

/// 是否有視角還原重試進行中（訊息泵據此在非打字期間續跑）。
pub fn view_restore_pending() -> bool {
    VIEW_RESTORE_UNTIL.load(Ordering::Acquire) != 0
}

/// 打字結束時呼叫：若輸入法內容是我們在打字期間掛上的，還原
/// 遊戲原本的停用狀態，免得駕駛期間輸入法吃掉遊戲鍵；遊戲自己
/// 掛的內容不動，其原生文字欄位照常可用輸入法。
///
/// # Safety
/// 與 [`feed_ime`] 相同。
pub unsafe fn release_ime(window: HWND) {
    UI_HIDE_UNTIL.store(tick_ms().saturating_add(2000), Ordering::Release);
    LAST_IME_CHOICE.store(u32::MAX, Ordering::Release);
    LAST_ACTIVATE_TICK.store(0, Ordering::Release);
    LAST_ENSURE_TICK.store(0, Ordering::Release);
    NATIVE_SET_FOR.store(usize::MAX, Ordering::Release);
    FOCUS_ACTIVATED_FOR.store(0, Ordering::Release);
    FOCUS_FIRST_TRY_TICK.store(0, Ordering::Release);
    TSF_CHECKED_FOR.store(0, Ordering::Release);
    // 下次選定再試掛鈎：降級與掛鈎成功記錄一併重置。
    FALLBACK_OWN_PINYIN.store(false, Ordering::Release);
    HOOK_READ_OK.store(false, Ordering::Release);
    HOOK_MISSES.store(0, Ordering::Release);
    ROUTE_LOGGED_FOR.store(0, Ordering::Release);
    ENGLISH_LOGGED_FOR.store(0, Ordering::Release);
    ENSURE_THREAD.store(0, Ordering::Release);
    PENDING_UI_ELEMENTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
    ACTIVE_UI_ELEMENTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
    clear_hook_sync();
    if WE_DISSOCIATED_IME.swap(false, Ordering::AcqRel) {
        // SAFETY: 以遊戲視窗呼叫 IMM 函數（見上）。
        unsafe {
            let _ = imm_associate_context_ex(window, std::ptr::null_mut(), IACE_DEFAULT);
        }
        log!("ime context restored after own pinyin");
        // SAFETY: 遊戲視窗執行緒上呼叫（呼叫者的約定）。
        unsafe { schedule_view_restore(window) };
        return;
    }
    if !WE_ASSOCIATED_IME.swap(false, Ordering::AcqRel) {
        // SAFETY: 遊戲視窗執行緒上呼叫（呼叫者的約定）。
        unsafe { schedule_view_restore(window) };
        return;
    }
    // SAFETY: 以遊戲視窗呼叫 IMM 函數（見上）。
    unsafe {
        let _ = imm_associate_context(window, std::ptr::null_mut());
    }
    log!("ime context released after typing");
    // SAFETY: 遊戲視窗執行緒上呼叫（呼叫者的約定）。
    unsafe { schedule_view_restore(window) };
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

/// IMM 候選清單讀取（imm.h 的 CANDIDATELIST）：倉頡／注音等系統
/// 輸入法組字時，把組字串與頭六個候選同步到頁面自家候選列，
/// 系統窗藏起後玩家仍看得到候選、按數字鍵選字。
#[link(name = "imm32")]
unsafe extern "system" {
    #[link_name = "ImmNotifyIME"]
    fn imm_notify_ime(context: HIMC, action: u32, index: u32, value: u32) -> i32;
    #[link_name = "ImmGetCandidateListW"]
    fn imm_get_candidate_list(
        context: HIMC,
        index: u32,
        list: *mut u8,
        length: u32,
    ) -> u32;
}

/// 上次同步的組字內容雜湊（相同不重送，免塞滿按鍵佇列）。
static LAST_SYNC_HASH: AtomicU64 = AtomicU64::new(0);

/// 讀系統組字串與候選並同步到頁面（內容變了才送）；組字結束
/// 時送空同步清掉自家候選列。拼音掛鈎主要經 TSF sink 同步，
/// 此 IMM 路徑作後備讀取與降級判定。
///
/// # Safety
/// 與 [`feed_ime`] 相同（遊戲視窗執行緒上呼叫）。
pub unsafe fn sync_ime_candidates(window: HWND) {
    // SAFETY: 以遊戲視窗呼叫 IMM 函數；內容在返回前釋放（見上）。
    let (compose, mut candidates): (String, Vec<String>) = unsafe {
        let context = ImmGetContext(window);
        if context.0.is_null() {
            (String::new(), Vec::new())
        } else {
            let compose: String = composition_text(context, GCS_COMPSTR);
            let mut candidates: Vec<String> = Vec::new();
            // CANDIDATELIST：dwSize, dwStyle, dwCount, dwSelection,
            // dwPageStart, dwPageSize, dwOffset[1..]（位元組偏移）。
            let needed: u32 = imm_get_candidate_list(context, 0, std::ptr::null_mut(), 0);
            if needed >= 28 && needed <= 65536 {
                let mut buffer = vec![0u8; needed as usize];
                let copied: u32 =
                    imm_get_candidate_list(context, 0, buffer.as_mut_ptr(), needed);
                if copied >= 28 {
                    let read_u32 = |offset: usize| -> u32 {
                        u32::from_ne_bytes(
                            buffer[offset..offset + 4].try_into().unwrap_or([0; 4]),
                        )
                    };
                    let count: usize = (read_u32(8) as usize).min(6);
                    for index in 0..count {
                        let offset: usize = read_u32(24 + index * 4) as usize;
                        if offset + 2 > buffer.len() {
                            continue;
                        }
                        let mut units: Vec<u16> = Vec::new();
                        let mut at: usize = offset;
                        while at + 2 <= buffer.len() && units.len() < 8 {
                            let unit: u16 =
                                u16::from_ne_bytes([buffer[at], buffer[at + 1]]);
                            if unit == 0 {
                                break;
                            }
                            units.push(unit);
                            at += 2;
                        }
                        if !units.is_empty() {
                            candidates.push(String::from_utf16_lossy(&units));
                        }
                    }
                }
            }
            let _ = ImmReleaseContext(window, context);
            (compose, candidates)
        }
    };
    // 讀完才藏系統窗：先藏後讀（english-fix）令 IMM 候選清單
    // 讀空，同步以空候選覆蓋 TSF 已讀候選，候選列空白。
    // SAFETY: 以遊戲視窗呼叫 IMM 函數；內容在返回前釋放。
    unsafe {
        if hide_system_ui() {
            let context = ImmGetContext(window);
            if !context.0.is_null() {
                hide_system_ime_windows(context);
                let _ = ImmReleaseContext(window, context);
            }
        }
    }
    // IMM 對 TSF 拼音常讀不到候選：以 TSF 掛鈎已讀候選補齊，
    // 絕不以空候選覆蓋自家橫條（組字有、候選空白的根因）。
    if !compose.is_empty() && candidates.is_empty() {
        candidates = HOOK_CANDIDATES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
    }
    if !compose.is_empty() {
        *HOOK_COMPOSE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = compose.clone();
    }
    // 掛鈎降級判定：拼音組字中但 TSF 與 IMM 都讀不到候選，
    // 連續四次即降級自家拼音詞庫（取消系統組字，之後字母走
    // 自家組字區），保證不出現無字可選；只限 companion 選
    // 拼音時（跟隨系統時頁面語言未必中文，維持系統路徑）。
    // SAFETY: 遊戲視窗執行緒上讀本執行緒配置（呼叫者的約定）。
    if pinyin_route(ime_choice(), unsafe { layout_id() })
        && !FALLBACK_OWN_PINYIN.load(Ordering::Acquire)
        && !compose.is_empty()
        && candidates.is_empty()
        && !HOOK_READ_OK.load(Ordering::Acquire)
    {
        let misses: u32 = HOOK_MISSES.fetch_add(1, Ordering::AcqRel) + 1;
        if misses >= 4 {
            FALLBACK_OWN_PINYIN.store(true, Ordering::Release);
            log!(
                "ime route: hook read no candidates {} times, falling back to own pinyin dictionary",
                misses
            );
            // SAFETY: 遊戲視窗執行緒上呼叫 IMM（呼叫者的約定）；
            // CPS_CANCEL = 0x0004，取消未完成的系統組字。
            unsafe {
                let context = ImmGetContext(window);
                if !context.0.is_null() {
                    let _ = imm_notify_ime(context, 0x0004, 0, 0);
                    let _ = ImmReleaseContext(window, context);
                }
            }
            push_ime_sync("", &[]);
            return;
        }
    }
    push_ime_sync(&compose, &candidates);
}

/// 把組字串與候選同步到頁面自家候選列（雜湊去重，相同不重送）。
fn push_ime_sync(compose: &str, candidates: &[String]) {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for character in compose.chars().chain(candidates.iter().flat_map(|c| c.chars())) {
        hash ^= u64::from(character);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= candidates.len() as u64;
    if LAST_SYNC_HASH.swap(hash, Ordering::AcqRel) == hash {
        return;
    }
    let Some(bridge) = bridge::get() else { return };
    let mut codes: Vec<u32> = vec![TypedKey::ImeSyncStart as u32];
    codes.extend(compose.chars().take(16).map(u32::from));
    for candidate in candidates {
        codes.push(TypedKey::ImeSyncSep as u32);
        codes.extend(candidate.chars().take(8).map(u32::from));
    }
    codes.push(TypedKey::ImeSyncEnd as u32);
    for code in codes {
        if !bridge.typing.keys.push(code) {
            log!("ime sync: queue full, candidate sync dropped");
            break;
        }
    }
}

/// 讀組字串／選定字（`which` 為 GCS_COMPSTR／GCS_RESULTSTR）。
///
/// # Safety
/// `context` 須為有效輸入法內容。
unsafe fn composition_text(
    context: HIMC,
    which: windows::Win32::UI::Input::Ime::IME_COMPOSITION_STRING,
) -> String {
    // SAFETY: 緩衝區大小先向 IMM 查詢（見上）。
    unsafe {
        let bytes: i32 = ImmGetCompositionStringW(context, which, None, 0);
        if bytes <= 0 {
            return String::new();
        }
        let mut buffer = vec![0u16; bytes as usize / 2];
        let copied: i32 = ImmGetCompositionStringW(
            context,
            which,
            Some(buffer.as_mut_ptr() as *mut std::ffi::c_void),
            bytes as u32,
        );
        if copied <= 0 {
            return String::new();
        }
        let units: usize = (copied as usize / 2).min(buffer.len());
        String::from_utf16_lossy(&buffer[..units])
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
    fn pinyin_route_covers_system_chinese_layout() {
        assert!(pinyin_route(InputMethodChoice::Pinyin, 0x809_0809));
        assert!(pinyin_route(InputMethodChoice::System, 0x804_0804));
        assert!(!pinyin_route(InputMethodChoice::System, 0x809_0809));
        assert!(!pinyin_route(InputMethodChoice::English, 0x804_0804));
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
    fn mouse_buttons_stay_the_games_while_typing() {
        // VK_LBUTTON 至 VK_XBUTTON2：畫面互動點按不被打字隱藏。
        for key in 0x01..=0x06 {
            assert!(stays_the_games(key));
        }
        assert!(!stays_the_games(u32::from(b'W')));
    }

    #[test]
    fn alt_stays_the_games_for_mouse_summon() {
        assert!(stays_the_games(VK_MENU.0 as u32));
        assert!(stays_the_games(0xa4));
        assert!(stays_the_games(0xa5));
        assert!(stays_the_games_scancode(0x38));
    }

    #[test]
    fn movement_threshold_is_in_kilometres_per_hour() {
        assert!(!truck_moving(0.0));
        assert!(!truck_moving(0.27));
        assert!(truck_moving(0.28));
        assert!(truck_moving(-1.0));
    }
}
