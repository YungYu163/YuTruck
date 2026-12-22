//! 畫面互動的 DirectInput 攔截層。
//!
//! 遊戲經 DirectInput 8 讀滑鼠。玩家按住互動鍵期間，本模組把滑鼠從遊戲手中接走：
//! 遊戲看不到移動與按鍵，視角便停留在車機畫面上；但遊戲先前已見到按下的按鈕，
//! 其放開仍會送達，不會有按鈕被永久卡住。滑鼠改經橋接的指標區塊送往應用程式，
//! 由它驅動 YestPlay 畫面。鍵盤通常由 `keyboard` 模組處理（遊戲以視窗訊息讀取、
//! 設定檔寫 `device keyboard \`sys.keyboard\``）；若設定檔改經 DirectInput 讀鍵盤
//! （`di8.keyboard`，機主的 ATS 設定即如此，2026-11-04），則在本模組攔截：
//! 玩家在 YestPlay 打字期間遊戲拿不到那些鍵，綁定給 YestPlay 的鍵則由按下到放開
//! 全程歸 YestPlay，與 `keyboard` 模組扣留訊息的方式一致（[`keybinds::taken`]）。
//! 少了這一步，ATS 的 Alt+1 仍會切換視角，因為遊戲是從 DirectInput 讀到那個 1。
//!
//! DirectInput 兩種回報方式都要覆蓋：即時狀態（`GetDeviceState`）與緩衝事件
//! （`GetDeviceData`）。同一隻滑鼠若兩種方式都被讀取，每次移動會在兩邊各出現
//! 一次；因此只要它正被緩衝讀取，移動便只從緩衝那邊取（TruckersMP 以即時方式
//! 讀 ETS2 的滑鼠、遊戲本身以緩衝方式讀時，游標曾因此走兩倍距離）。攔截對象是
//! 遊戲自己取得的 `DirectInput8Create` 所造出的滑鼠與鍵盤的函數（遊戲資料夾裏的
//! DLL 可以冒充 dinput8.dll、交出自家裝置，Snowy Moon 的便是如此），每個不同的
//! 函數各攔一次；每台裝置只按其能力分類一次。同一執行緒巢狀呼叫時只看最外層
//! （一台裝置的函數可能呼叫另一台的，兩者都被攔截），因為那才是遊戲最終拿到的
//! 結果。遊戲以自家資料格式讀滑鼠，各軸與按鈕在格式中的位置一律向 DirectInput
//! 查詢，不作假設（見 [`PointerLayout`]）。

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use yestplay_shared::{DEFAULT_INTERACTION_KEY, PointerBlock};
use windows::Win32::Devices::HumanInterfaceDevice::{
    DI8DEVTYPE_KEYBOARD, DI8DEVTYPE_MOUSE, DIDEVCAPS, DIDEVICEOBJECTDATA, DIDEVICEOBJECTINSTANCEA,
    DIDEVICEOBJECTINSTANCEW, DIGDD_PEEK, DIPH_BYOFFSET, DIRECTINPUT_VERSION, DirectInput8Create, GUID_Button,
    GUID_SysKeyboard, GUID_SysMouse, GUID_XAxis, GUID_YAxis, GUID_ZAxis, IDirectInput8A, IDirectInput8W,
    IDirectInputDevice8A, IDirectInputDevice8W,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, MAPVK_VSC_TO_VK_EX, MapVirtualKeyW};
use windows::core::{GUID, HRESULT, Interface};

use crate::hooks::{guarded, hook, vtable_entry};
use crate::{bridge, keybinds, log, typing};

// ---------------------------------------------------------------------------
// 常數與型別
// ---------------------------------------------------------------------------

// IDirectInputDevice8 虛擬函數表槽位（IUnknown 佔 0..2）。
const SLOT_READ_STATE: usize = 9;
const SLOT_READ_DATA: usize = 10;

/// 探測滑鼠資料格式時掃描的位移上限。DirectInput 自家滑鼠格式只有 16 或 20 位元組，
/// 但遊戲可能用更大的格式讀滑鼠：ETS2 用搖桿式格式，按鈕在第 64 位元組之後
/// （`DIJOYSTATE2` 共 272 位元組）。
const FORMAT_PROBE_LIMIT: u32 = 512;
/// YestPlay 使用的滑鼠按鈕數：左、右、中。
const TRACKED_BUTTONS: usize = 3;
/// `DIDFT_PSHBUTTON | DIDFT_TGLBUTTON`：該物件是按鈕。
const BUTTON_TYPE_MASK: u32 = 0x0c;
/// 鍵盤即時狀態的位元組數（每鍵一位元組）。
const KEY_STATE_BYTES: u32 = 256;
/// 緩衝事件中必讀的頭部長度：物件位移與數值，各版本結構都以這兩個欄位開頭
/// （也可能是 DirectX 3 的較短結構）。
const EVENT_PREFIX_BYTES: usize = 8;
/// 緩衝讀取多新之內，即時讀取的移動要讓路（遊戲每幀都會讀）。
const BUFFERED_FRESHNESS: Duration = Duration::from_millis(500);

/// 資料格式中的一個物件：位移、種類（`GUID_XAxis`、`GUID_Button` 等）與 `dwType`。
type FormatEntry = (u32, GUID, u32);
type ReadStateFn = unsafe extern "system" fn(*mut c_void, u32, *mut c_void) -> HRESULT;
type ReadDataFn =
    unsafe extern "system" fn(*mut c_void, u32, *mut DIDEVICEOBJECTDATA, *mut u32, u32) -> HRESULT;

/// 可能出現的不同 `GetDeviceState`／`GetDeviceData` 數量上限：ANSI 與 Unicode
/// 介面各一隻滑鼠、一隻鍵盤（它們可能共用函數，也可能不共用；每個不同的函數
/// 各有自己的攔截槽）。
const HOOK_LANES: usize = 4;
static STATE_ORIGINALS: [AtomicUsize; HOOK_LANES] = [const { AtomicUsize::new(0) }; HOOK_LANES];
static DATA_ORIGINALS: [AtomicUsize; HOOK_LANES] = [const { AtomicUsize::new(0) }; HOOK_LANES];
const STATE_DETOUR_LANES: [ReadStateFn; HOOK_LANES] =
    [state_lane::<0>, state_lane::<1>, state_lane::<2>, state_lane::<3>];
const DATA_DETOUR_LANES: [ReadDataFn; HOOK_LANES] =
    [data_lane::<0>, data_lane::<1>, data_lane::<2>, data_lane::<3>];

thread_local! {
    /// 本執行緒目前巢狀在被攔截的 DirectInput 呼叫裏多深：只看最外層的結果。
    static CALL_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// 執行 `call`（被攔截函數的原版），並回報它是否為本執行緒的最外層呼叫。
fn run_tracked<T>(call: impl FnOnce() -> T) -> (T, bool) {
    let entered_at = CALL_DEPTH.with(|depth| depth.replace(depth.get() + 1));
    let outcome = call();
    CALL_DEPTH.with(|depth| depth.set(entered_at));
    (outcome, entered_at == 0)
}

/// 鎖定一個互斥量；若先前持有者 panic 而令鎖中毒，照樣取回裏面的資料繼續用
/// （輸入路徑不能因為一次 panic 就永久失效）。
fn grab<'a, T>(cell: &'a Mutex<T>) -> MutexGuard<'a, T> {
    cell.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 位元組／數值是否代表「按下」：DirectInput 以最高位表示按下（0x80）。
fn is_pressed(value: u32) -> bool {
    value & 0x80 != 0
}

/// DirectInput 鍵盤上被遊戲扣留的鍵（以 `DIK_` 代碼索引，即它在狀態中的位移），
/// 扣留至放開為止：按下時綁定給 YestPlay 且該綁定正生效的鍵（[`keybinds::taken`]）。
static CAPTURED_DI_KEYS: [AtomicBool; KEY_STATE_BYTES as usize] =
    [const { AtomicBool::new(false) }; KEY_STATE_BYTES as usize];

// ---------------------------------------------------------------------------
// 裝置分類與滑鼠格式佈局
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeviceClass {
    Mouse(PointerLayout),
    Keyboard,
    Other,
}

/// 滑鼠各物件在遊戲所設資料格式中的位置：即時狀態內的位移，同時也是緩衝事件的
/// `dwOfs`。軸是 4 位元組相對計數，按鈕是 1 位元組（按下 = 0x80）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PointerLayout {
    axis_x: Option<u32>,
    axis_y: Option<u32>,
    wheel_axis: Option<u32>,
    button_offsets: [Option<u32>; TRACKED_BUTTONS],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PointerPart {
    AxisX,
    AxisY,
    Wheel,
    Button(usize),
}

impl PointerLayout {
    /// 資料格式中位於 `offset` 的物件（若是 YestPlay 使用的其中一個）。
    fn part_at(&self, offset: u32) -> Option<PointerPart> {
        let wanted = Some(offset);
        if wanted == self.axis_x {
            Some(PointerPart::AxisX)
        } else if wanted == self.axis_y {
            Some(PointerPart::AxisY)
        } else if wanted == self.wheel_axis {
            Some(PointerPart::Wheel)
        } else {
            self.button_offsets
                .iter()
                .position(|slot| *slot == wanted)
                .map(PointerPart::Button)
        }
    }

    /// 向 DirectInput 查詢裝置目前的資料格式在每個位移放了甚麼。
    ///
    /// # Safety
    /// `device` 必須是存活的 DirectInput 裝置（遊戲自己的呼叫傳入的那台）。
    unsafe fn survey(device: *mut c_void) -> Self {
        // SAFETY: 存活的 DirectInput 裝置（呼叫者的合約）。
        unsafe {
            let entries: Vec<FormatEntry> = (0..FORMAT_PROBE_LIMIT)
                .filter_map(|offset| {
                    entry_at_offset(device, offset).map(|(kind, object_type)| (offset, kind, object_type))
                })
                .collect();
            log!(
                "mouse data format: {}",
                entries
                    .iter()
                    .map(|(offset, kind, t)| format!("{offset}: {kind:?} {t:#x}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            Self::build_from_entries(&entries)
        }
    }

    /// 由格式物件清單組出佈局。按鈕靠編號分辨：DirectInput 把滑鼠物件編在同一
    /// 序列裏（系統滑鼠的按鈕排在三軸之後），編號最小的是左鍵，其次右鍵、中鍵。
    fn build_from_entries(entries: &[FormatEntry]) -> Self {
        let mut layout = Self::default();
        let mut numbered_buttons: Vec<(u32, u32)> = Vec::new();
        for &(offset, kind, object_type) in entries {
            if kind == GUID_XAxis {
                layout.axis_x = Some(offset);
            } else if kind == GUID_YAxis {
                layout.axis_y = Some(offset);
            } else if kind == GUID_ZAxis {
                layout.wheel_axis = Some(offset);
            } else if kind == GUID_Button || object_type & BUTTON_TYPE_MASK != 0 {
                // DIDFT_GETINSTANCE：物件編號在 dwType 的高位。
                numbered_buttons.push(((object_type >> 8) & 0xffff, offset));
            }
        }
        // 以 (編號, 位移) 排序：編號相同時位移小者先，次序穩定可預期。
        numbered_buttons.sort_unstable();
        for (slot, (_, offset)) in layout.button_offsets.iter_mut().zip(numbered_buttons) {
            *slot = Some(offset);
        }
        layout
    }
}

/// 裝置資料格式在 `offset` 處物件的種類（`GUID_XAxis`、`GUID_Button` 等）與
/// `dwType`。Unicode 與 ANSI 介面的結構大小不同；裝置只會是其中一種。
///
/// # Safety
/// 與 [`PointerLayout::survey`] 相同。
unsafe fn entry_at_offset(device: *mut c_void, offset: u32) -> Option<(GUID, u32)> {
    // SAFETY: 存活的 DirectInput 裝置（呼叫者的合約）；info 是已設定大小的本機
    // 結構，符合呼叫要求（全零對它們是合法初值）。
    unsafe {
        let unicode = IDirectInputDevice8W::from_raw_borrowed(&device)?;
        let mut info: DIDEVICEOBJECTINSTANCEW = std::mem::zeroed();
        info.dwSize = size_of::<DIDEVICEOBJECTINSTANCEW>() as u32;
        if unicode.GetObjectInfo(&mut info, offset, DIPH_BYOFFSET).is_ok() {
            return Some((info.guidType, info.dwType));
        }
        let ansi = IDirectInputDevice8A::from_raw_borrowed(&device)?;
        let mut info: DIDEVICEOBJECTINSTANCEA = std::mem::zeroed();
        info.dwSize = size_of::<DIDEVICEOBJECTINSTANCEA>() as u32;
        ansi.GetObjectInfo(&mut info, offset, DIPH_BYOFFSET).ok()?;
        Some((info.guidType, info.dwType))
    }
}

/// 每台裝置的分類快取（以裝置指標為鍵），只查一次。
static CLASS_CACHE: LazyLock<Mutex<HashMap<usize, DeviceClass>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// 每台裝置的緩衝輸入已告知遊戲按下、尚未放開的滑鼠按鈕（以佈局中的索引為位元）：
/// 玩家使用畫面期間，這些按鈕的放開仍要送達遊戲。
static GAME_BUTTONS_HELD: LazyLock<Mutex<HashMap<usize, u8>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// 畫面互動目前是否生效（供偵測變化、發佈給應用程式）。
static SCREEN_IN_USE: AtomicBool = AtomicBool::new(false);
/// 每隻滑鼠最近一次被真正緩衝讀取（非 peek）的時刻，不論由誰讀：其移動與滾輪
/// 之後只從緩衝讀取取，即時讀取只貢獻按鈕。
static LAST_BUFFERED_AT: LazyLock<Mutex<HashMap<usize, Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 滑鼠的即時讀取是否應移動畫面游標：若它同時被緩衝讀取則否（兩邊都會回報
/// 每一次移動，取兩邊會走兩倍）。
fn immediate_may_move(last_buffered: Option<Instant>, now: Instant) -> bool {
    last_buffered.is_none_or(|at| now.saturating_duration_since(at) >= BUFFERED_FRESHNESS)
}

// ---------------------------------------------------------------------------
// 安裝攔截
// ---------------------------------------------------------------------------

/// # Safety
/// 在遊戲程序內、攔截啟用之前呼叫（[`crate::hooks::enable_all`]）。
pub unsafe fn install() -> Result<(), String> {
    // SAFETY: 這裏造出的是一次性 DirectInput 物件，只為讀取其函數位置：那是
    // dinput8.dll 自家的函數（或冒充者的），以簽名完全吻合的 detour 攔截（見下），
    // 物件釋放後函數位置仍然有效。
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let mut unicode: Option<IDirectInput8W> = None;
        DirectInput8Create(
            instance.into(),
            DIRECTINPUT_VERSION,
            &IDirectInput8W::IID,
            &mut unicode as *mut _ as _,
            None,
        )
        .map_err(|e| format!("DirectInput8Create (W): {e}"))?;
        let mut ansi: Option<IDirectInput8A> = None;
        DirectInput8Create(instance.into(), DIRECTINPUT_VERSION, &IDirectInput8A::IID, &mut ansi as *mut _ as _, None)
            .map_err(|e| format!("DirectInput8Create (A): {e}"))?;
        let (Some(unicode), Some(ansi)) = (unicode, ansi) else {
            return Err("DirectInput8Create returned null".into());
        };

        // 每種介面各造一隻滑鼠與一隻鍵盤，讀其函數位置（DirectInput 自家的，或
        // 遊戲資料夾裏冒充者的）；這些一次性物件釋放後位置仍然有效。
        let mut discovered: Vec<(usize, usize, String)> = Vec::new();
        for (guid, name) in [(GUID_SysMouse, "mouse"), (GUID_SysKeyboard, "keyboard")] {
            let mut device_w: Option<IDirectInputDevice8W> = None;
            unicode.CreateDevice(&guid, &mut device_w, None).map_err(|e| format!("CreateDevice {name} (W): {e}"))?;
            let mut device_a: Option<IDirectInputDevice8A> = None;
            ansi.CreateDevice(&guid, &mut device_a, None).map_err(|e| format!("CreateDevice {name} (A): {e}"))?;
            let (Some(device_w), Some(device_a)) = (device_w, device_a) else {
                return Err(format!("CreateDevice {name} returned null"));
            };
            for (raw, interface) in [(device_w.as_raw(), "W"), (device_a.as_raw(), "A")] {
                let state_addr = vtable_entry(raw, SLOT_READ_STATE);
                let data_addr = vtable_entry(raw, SLOT_READ_DATA);
                discovered.push((state_addr, data_addr, format!("IDirectInputDevice8{interface} ({name})")));
            }
        }
        // 每個不同的函數只攔一次，依發現次序分配攔截槽；同一裝置先裝即時讀取、
        // 再裝緩衝讀取，次序與基準一致。
        let mut hooked_states: Vec<usize> = Vec::new();
        let mut hooked_datas: Vec<usize> = Vec::new();
        for (state_addr, data_addr, name) in &discovered {
            if !hooked_states.contains(state_addr) {
                let lane = hooked_states.len();
                hooked_states.push(*state_addr);
                let name = format!("{name}::GetDeviceState");
                hook(*state_addr, STATE_DETOUR_LANES[lane] as *mut c_void, &STATE_ORIGINALS[lane], &name)?;
            }
            if !hooked_datas.contains(data_addr) {
                let lane = hooked_datas.len();
                hooked_datas.push(*data_addr);
                let name = format!("{name}::GetDeviceData");
                hook(*data_addr, DATA_DETOUR_LANES[lane] as *mut c_void, &DATA_ORIGINALS[lane], &name)?;
            }
        }
        Ok(())
    }
}

/// # Safety
/// 代替第 `N` 槽攔截的 `GetDeviceState` 被呼叫，參數與原呼叫相同。
unsafe extern "system" fn state_lane<const N: usize>(
    device: *mut c_void,
    size: u32,
    data: *mut c_void,
) -> HRESULT {
    // SAFETY: 符合 dispatch_state_read 的要求：本槽的 trampoline 與遊戲的參數。
    unsafe { dispatch_state_read(&STATE_ORIGINALS[N], device, size, data) }
}

/// # Safety
/// 代替第 `N` 槽攔截的 `GetDeviceData` 被呼叫，參數與原呼叫相同。
unsafe extern "system" fn data_lane<const N: usize>(
    device: *mut c_void,
    object_size: u32,
    data: *mut DIDEVICEOBJECTDATA,
    count: *mut u32,
    flags: u32,
) -> HRESULT {
    // SAFETY: 符合 dispatch_data_read 的要求：本槽的 trampoline 與遊戲的參數。
    unsafe { dispatch_data_read(&DATA_ORIGINALS[N], device, object_size, data, count, flags) }
}

/// # Safety
/// `trampoline` 存有一個 `GetDeviceState` 的 trampoline；其餘是遊戲傳給它的參數。
unsafe fn dispatch_state_read(
    trampoline: &AtomicUsize,
    device: *mut c_void,
    size: u32,
    data: *mut c_void,
) -> HRESULT {
    // SAFETY: trampoline 在攔截啟用前已存好（先 install、後 enable_all），即原版
    // 函數，以呼叫者原封不動的參數呼叫。狀態只在填好後（data 非空）才檢視。
    unsafe {
        let original: ReadStateFn = std::mem::transmute(trampoline.load(Ordering::Acquire));
        let (result, was_outermost) = run_tracked(|| original(device, size, data));
        if was_outermost && result.is_ok() && !data.is_null() {
            guarded(|| handle_immediate(device, size, data as *mut u8));
        }
        result
    }
}

/// # Safety
/// `trampoline` 存有一個 `GetDeviceData` 的 trampoline；其餘是遊戲傳給它的參數。
unsafe fn dispatch_data_read(
    trampoline: &AtomicUsize,
    device: *mut c_void,
    object_size: u32,
    data: *mut DIDEVICEOBJECTDATA,
    count: *mut u32,
    flags: u32,
) -> HRESULT {
    // SAFETY: trampoline 在攔截啟用前已存好（先 install、後 enable_all），即原版
    // 函數，以呼叫者原封不動的參數呼叫。事件只在計數後（count 非空）才檢視。
    unsafe {
        let original: ReadDataFn = std::mem::transmute(trampoline.load(Ordering::Acquire));
        let (result, was_outermost) = run_tracked(|| original(device, object_size, data, count, flags));
        if was_outermost && result.is_ok() && !count.is_null() {
            guarded(|| handle_buffered(device, object_size, data, count, flags));
        }
        result
    }
}

// ---------------------------------------------------------------------------
// 即時狀態與緩衝事件的處理
// ---------------------------------------------------------------------------

/// 即時輸入：裝置此刻的完整狀態。
///
/// # Safety
/// `state` 是 `device` 的 `size` 位元組狀態，剛由原版 `GetDeviceState` 填好。
unsafe fn handle_immediate(device: *mut c_void, size: u32, state: *mut u8) {
    // SAFETY: `state` 是原版呼叫剛填好的 `size` 位元組；所有讀寫都在範圍內
    // （每軸與每按鈕都先與 `size` 核對）。
    unsafe {
        let class = classify_device(device);
        if class == DeviceClass::Keyboard && size == KEY_STATE_BYTES {
            let typing_now = typing::typing();
            for code in 0..KEY_STATE_BYTES {
                let slot = state.add(code as usize);
                // 玩家在 YestPlay 打字期間，鍵盤的鍵歸 YestPlay（遊戲自家的除外）；
                // 綁定給 YestPlay 的鍵則由按下到放開全程歸 YestPlay。打字扣留優先
                // 短路，不再查綁定扣留，避免無謂的副作用。
                let swallowed_for_typing = typing_now && !typing::stays_the_games_scancode(code);
                if swallowed_for_typing || key_is_captured(code, is_pressed(u32::from(*slot))) {
                    *slot = 0;
                }
            }
        }
        if !interaction_active() {
            return;
        }
        if let DeviceClass::Mouse(layout) = class {
            // 讀一軸的相對計數；格式沒有該軸、或狀態太短放不下時當作零。
            let read_axis = |offset: Option<u32>| -> i32 {
                match offset {
                    Some(offset) if offset + 4 <= size => {
                        (state.add(offset as usize) as *const i32).read_unaligned()
                    }
                    _ => 0,
                }
            };
            let (dx, dy) = (read_axis(layout.axis_x), read_axis(layout.axis_y));
            let last_buffered = grab(&LAST_BUFFERED_AT).get(&(device as usize)).copied();
            let may_move = immediate_may_move(last_buffered, Instant::now());
            TALLY.note_immediate(dx, dy, may_move);
            if may_move {
                push_motion(dx, dy, read_axis(layout.wheel_axis));
            }
            let mut pressed_bits: u32 = 0;
            for (index, offset) in layout.button_offsets.iter().enumerate() {
                if let Some(offset) = *offset
                    && offset < size
                    && is_pressed(u32::from(*state.add(offset as usize)))
                {
                    pressed_bits |= 1 << index;
                }
            }
            publish_buttons(pressed_bits);
            // 遊戲那邊甚麼都看不到：整個狀態清零。
            std::ptr::write_bytes(state, 0, size as usize);
        }
    }
}

/// 緩衝輸入：自上次讀取以來的事件。互動期間滑鼠事件改送畫面，遊戲只收到它先前
/// 見到按下的按鈕的放開；玩家在 YestPlay 打字期間，鍵盤事件只剩遊戲自家的鍵。
///
/// # Safety
/// 原版 `GetDeviceData` 填好後的遊戲參數：`count` 非空，`data`（若有）放有
/// 那麼多個各 `object_size` 位元組的事件。
unsafe fn handle_buffered(
    device: *mut c_void,
    object_size: u32,
    data: *mut DIDEVICEOBJECTDATA,
    count: *mut u32,
    flags: u32,
) {
    // SAFETY: `data` 裏是原版呼叫剛寫入的 `count` 個各 `object_size` 位元組的事件
    // （大小已核對放得下事件頭部）；只讀那些，並只保留更少。
    unsafe {
        let class = classify_device(device);
        if class == DeviceClass::Other {
            return;
        }
        let peeking = flags & DIGDD_PEEK != 0;
        if matches!(class, DeviceClass::Mouse(_)) && !peeking {
            grab(&LAST_BUFFERED_AT).insert(device as usize, Instant::now());
        }
        let interacting = interaction_active();
        // 沒有事件可看（遊戲在計數或清空），或事件太短讀不了：互動期間一律報零個。
        if data.is_null() || (object_size as usize) < EVENT_PREFIX_BYTES {
            if interacting {
                *count = 0;
            }
            return;
        }
        let event_bytes =
            std::slice::from_raw_parts_mut(data as *mut u8, *count as usize * object_size as usize);
        // peek 只是偷看，事件仍留在緩衝裏：等遊戲真正讀取時才接走。
        let kept = match class {
            DeviceClass::Mouse(layout) => {
                let mut held_map = grab(&GAME_BUTTONS_HELD);
                let held_entry = held_map.entry(device as usize).or_default();
                let mut held_now: u8 = *held_entry;
                if interacting && !peeking {
                    TALLY.note_buffered_read();
                }
                let kept = filter_events_in_place(event_bytes, object_size as usize, |offset, value| {
                    let part = layout.part_at(offset);
                    if interacting && !peeking {
                        if matches!(part, Some(PointerPart::AxisX | PointerPart::AxisY)) {
                            TALLY.note_buffered_motion(value as i32);
                        }
                        forward_to_screen(part, value);
                    }
                    event_reaches_game(part, is_pressed(value), interacting, &mut held_now)
                });
                // peek 期間對 held_now 的推演不落盤：事件還沒真正被讀走。
                if !peeking {
                    *held_entry = held_now;
                }
                kept
            }
            DeviceClass::Keyboard => {
                let typing_now = typing::typing();
                filter_events_in_place(event_bytes, object_size as usize, |offset, value| {
                    let swallowed_for_typing =
                        typing_now && !typing::stays_the_games_scancode(offset);
                    // peek 會在真正讀取時再看一次：此刻不算按下也不算放開，只查
                    // 是否已被扣留、或這一下按下是否屬於 YestPlay。
                    let captured = offset < KEY_STATE_BYTES
                        && if peeking {
                            CAPTURED_DI_KEYS[offset as usize].load(Ordering::Acquire)
                                || (is_pressed(value) && keybinds::taken(virtual_key_for(offset)))
                        } else {
                            key_is_captured(offset, is_pressed(value))
                        };
                    !swallowed_for_typing && !captured
                })
            }
            DeviceClass::Other => return,
        };
        *count = kept as u32;
    }
}

/// 遊戲此刻是否被扣留 DirectInput 鍵盤的 `code` 鍵（`DIK_` 代碼），該鍵目前
/// `down` 或否：綁定給 YestPlay 且綁定正生效的鍵，按下後歸 YestPlay 直至放開，
/// 放開本身也扣留（與 `keyboard` 模組扣留一整下按鍵訊息的方式一致）。
fn key_is_captured(code: u32, down: bool) -> bool {
    let Some(flag) = CAPTURED_DI_KEYS.get(code as usize) else { return false };
    if !down {
        // 放開：回報先前是否被扣留，並解除扣留。
        return flag.swap(false, Ordering::AcqRel);
    }
    if !flag.load(Ordering::Acquire) && keybinds::taken(virtual_key_for(code)) {
        flag.store(true, Ordering::Release);
    }
    flag.load(Ordering::Acquire)
}

/// DirectInput 鍵盤 `code` 鍵的虛擬鍵代碼：其掃描碼（`DIK_` 代碼即掃描碼，
/// 擴充鍵帶 0x80）經鍵盤佈局映射的結果，與按鍵訊息 `wParam` 的寫法相同
/// （Shift、Ctrl、Alt 分左右）。
fn virtual_key_for(code: u32) -> u32 {
    let scancode = (code & 0x7f) | if code & 0x80 != 0 { 0xe000 } else { 0 };
    // SAFETY: 純查表，沒有指標。
    unsafe { MapVirtualKeyW(scancode, MAPVK_VSC_TO_VK_EX) }
}

/// 由事件位元組讀一個小端 u32。
fn read_le_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// 只保留 `keep` 說要的緩衝事件（傳入每件的物件位移與數值），依原次序壓到
/// `events` 前端（每件 `size` 位元組，至少 [`EVENT_PREFIX_BYTES`]）；回傳保留件數。
fn filter_events_in_place(
    events: &mut [u8],
    size: usize,
    mut keep: impl FnMut(u32, u32) -> bool,
) -> usize {
    let total = events.len() / size;
    let mut kept: usize = 0;
    for index in 0..total {
        let at = index * size;
        let offset = read_le_u32(events, at);
        let value = read_le_u32(events, at + 4);
        if keep(offset, value) {
            if kept != index {
                events.copy_within(at..at + size, kept * size);
            }
            kept += 1;
        }
    }
    kept
}

/// 一件滑鼠事件是否送達遊戲，同時在 `held` 追蹤遊戲已見到按下的按鈕：玩家不在
/// 用畫面時全部送達；使用畫面期間，只送它正按住的按鈕的放開。
fn event_reaches_game(
    part: Option<PointerPart>,
    pressed: bool,
    interacting: bool,
    held: &mut u8,
) -> bool {
    match part {
        Some(PointerPart::Button(index)) => {
            let bit: u8 = 1 << index;
            if !interacting {
                if pressed {
                    *held |= bit;
                } else {
                    *held &= !bit;
                }
                true
            } else if !pressed && *held & bit != 0 {
                *held &= !bit;
                true
            } else {
                false
            }
        }
        _ => !interacting,
    }
}

// ---------------------------------------------------------------------------
// 移動來源統計（玩家停用畫面時記入日誌）
// ---------------------------------------------------------------------------

/// 玩家使用畫面期間，畫面滑鼠移動的來源統計：即時讀取（`GetDeviceState`）與
/// 緩衝讀取（`GetDeviceData`）各多少次、多少移動量（滑鼠計數，x 與 y 以無號
/// 相加），以及因滑鼠同時被緩衝讀取而被即時讀取捨棄的移動量
/// （[`immediate_may_move`]）。
struct MovementTally {
    immediate_reads: AtomicU64,
    immediate_moving: AtomicU64,
    immediate_counts: AtomicU64,
    immediate_skipped: AtomicU64,
    buffered_reads: AtomicU64,
    buffered_motion_events: AtomicU64,
    buffered_counts: AtomicU64,
}

static TALLY: MovementTally = MovementTally {
    immediate_reads: AtomicU64::new(0),
    immediate_moving: AtomicU64::new(0),
    immediate_counts: AtomicU64::new(0),
    immediate_skipped: AtomicU64::new(0),
    buffered_reads: AtomicU64::new(0),
    buffered_motion_events: AtomicU64::new(0),
    buffered_counts: AtomicU64::new(0),
};

impl MovementTally {
    fn note_immediate(&self, dx: i32, dy: i32, taken: bool) {
        self.immediate_reads.fetch_add(1, Ordering::Relaxed);
        if dx != 0 || dy != 0 {
            let counts = u64::from(dx.unsigned_abs() + dy.unsigned_abs());
            self.immediate_moving.fetch_add(1, Ordering::Relaxed);
            self.immediate_counts.fetch_add(counts, Ordering::Relaxed);
            if !taken {
                self.immediate_skipped.fetch_add(counts, Ordering::Relaxed);
            }
        }
    }

    fn note_buffered_read(&self) {
        self.buffered_reads.fetch_add(1, Ordering::Relaxed);
    }

    fn note_buffered_motion(&self, value: i32) {
        self.buffered_motion_events.fetch_add(1, Ordering::Relaxed);
        self.buffered_counts.fetch_add(u64::from(value.unsigned_abs()), Ordering::Relaxed);
    }

    /// 把自上次以來累積的數字記入日誌，並歸零重新計。
    fn drain_to_log(&self) {
        let take = |counter: &AtomicU64| counter.swap(0, Ordering::Relaxed);
        log!(
            "mouse while interacting: immediate reads {} ({} with movement, {} counts, {} left out), buffered reads {} ({} movement events, {} counts)",
            take(&self.immediate_reads),
            take(&self.immediate_moving),
            take(&self.immediate_counts),
            take(&self.immediate_skipped),
            take(&self.buffered_reads),
            take(&self.buffered_motion_events),
            take(&self.buffered_counts)
        );
    }
}

/// 玩家使用畫面期間的一件滑鼠事件：轉送畫面。
fn forward_to_screen(part: Option<PointerPart>, value: u32) {
    match part {
        Some(PointerPart::AxisX) => push_motion(value as i32, 0, 0),
        Some(PointerPart::AxisY) => push_motion(0, value as i32, 0),
        Some(PointerPart::Wheel) => push_motion(0, 0, value as i32),
        Some(PointerPart::Button(index)) => {
            if let Some(pointer) = shared_pointer() {
                if is_pressed(value) {
                    pointer.buttons.fetch_or(1 << index, Ordering::AcqRel);
                } else {
                    pointer.buttons.fetch_and(!(1 << index), Ordering::AcqRel);
                }
            }
        }
        None => {}
    }
}

// ---------------------------------------------------------------------------
// 互動鍵與畫面使用狀態
// ---------------------------------------------------------------------------

/// 玩家是否正在使用畫面：YestPlay 在畫面上，且互動鍵（玩家經橋接的選擇）被按住
/// 或已切換開啟。狀態變化會發佈給應用程式。YestPlay 不在畫面上時，互動鍵不從
/// 遊戲手上拿走任何東西。
pub fn interaction_active() -> bool {
    // 遊戲暫停期間永不生效：它的選單與地圖要用滑鼠（機主 2026-10-21：切換開啟後
    // 選單用不了）。
    let active = bridge::screen_on() && !crate::telemetry::paused() && key_says_active();
    if SCREEN_IN_USE.swap(active, Ordering::AcqRel) != active {
        log!("screen interaction {}", if active { "on" } else { "off" });
        if !active {
            TALLY.drain_to_log();
        }
        if let Some(pointer) = shared_pointer() {
            if !active {
                pointer.buttons.store(0, Ordering::Release);
            }
            pointer.active.store(active as u32, Ordering::Release);
        }
    }
    active
}

/// 互動鍵是否表示正在使用畫面（不論 YestPlay 是否在畫面上）：被按住，或
/// （依玩家選擇）已切換開啟。
fn key_says_active() -> bool {
    if toggle_enabled() {
        TOGGLED_ON.load(Ordering::Acquire)
    } else {
        interaction_key_is_down()
    }
}

/// 互動鍵此刻是否被按下。
fn interaction_key_is_down() -> bool {
    let key = match bridge::get().map(|bridge| bridge.host.interaction_key.load(Ordering::Acquire)) {
        Some(key) if key != 0 => key,
        _ => DEFAULT_INTERACTION_KEY,
    };
    // SAFETY: 純查詢，沒有指標。
    unsafe { GetAsyncKeyState(key as i32) as u16 & 0x8000 != 0 }
}

/// 互動鍵是否為「按一下開始用畫面、再按一下停止」的切換模式，而非按住模式。
fn toggle_enabled() -> bool {
    bridge::get().is_some_and(|bridge| bridge.host.interaction_toggle.load(Ordering::Acquire) == 1)
}

/// 切換模式下：玩家是否已開啟畫面使用。
static TOGGLED_ON: AtomicBool = AtomicBool::new(false);
/// 上一幀互動鍵是否被按下。
static PREVIOUS_KEY_DOWN: AtomicBool = AtomicBool::new(false);

/// 每幀呼叫一次：切換模式下，互動鍵每按一下便開／關畫面使用。YestPlay 不在
/// 畫面上時、以及遊戲暫停時，一律關閉。
pub fn on_frame() {
    let pressed = newly_down(&PREVIOUS_KEY_DOWN, interaction_key_is_down());
    let forced_off = if !toggle_enabled() {
        Some("held mode")
    } else if !bridge::screen_on() {
        Some("YestPlay not on the screen")
    } else if crate::telemetry::paused() {
        // 遊戲選單需要滑鼠；回到遊戲後再按一下便可重新使用畫面。
        Some("the game paused")
    } else {
        None
    };
    if let Some(why) = forced_off {
        if TOGGLED_ON.swap(false, Ordering::AcqRel) {
            log!("screen use toggled off: {why}");
        }
        return;
    }
    if pressed {
        TOGGLED_ON.fetch_xor(true, Ordering::AcqRel);
    }
}

/// 一個鍵此刻是否按下、而上次查看時沒有（`was_down` 會記下 `down` 供下次比較）。
/// 不論上次結果如何都要記下：若只在按下時才記（`down && !was_down.swap(down)`，
/// 放開時跳過 swap），第一次放開永遠看不到，之後的按下也再數不到
/// （機主 2026-10-21：切換開啟後，鍵再也切換不回去）。
pub fn newly_down(was_down: &AtomicBool, down: bool) -> bool {
    let before = was_down.swap(down, Ordering::AcqRel);
    down && !before
}

/// 把滑鼠移動量累加進橋接的指標區塊。
fn push_motion(dx: i32, dy: i32, wheel: i32) {
    if let Some(pointer) = shared_pointer() {
        pointer.dx.fetch_add(dx, Ordering::AcqRel);
        pointer.dy.fetch_add(dy, Ordering::AcqRel);
        pointer.wheel.fetch_add(wheel, Ordering::AcqRel);
    }
}

/// 把目前按住的按鈕位元發佈到指標區塊（只保留左、右、中三位）。
fn publish_buttons(bits: u32) {
    if let Some(pointer) = shared_pointer() {
        pointer
            .buttons
            .store(bits & (PointerBlock::LEFT | PointerBlock::RIGHT | PointerBlock::MIDDLE), Ordering::Release);
    }
}

fn shared_pointer() -> Option<&'static PointerBlock> {
    bridge::get().map(|bridge| &bridge.plugin.pointer)
}

/// 這台裝置是甚麼種類，按其能力判定（每台只查一次，結果快取）。
///
/// # Safety
/// `device` 必須是存活的 DirectInput 裝置（遊戲自己的呼叫傳入的那台）。
unsafe fn classify_device(device: *mut c_void) -> DeviceClass {
    // SAFETY: 存活的 DirectInput 裝置（呼叫者的合約）；`caps` 是已設定大小的本機結構。
    unsafe {
        let mut cache = grab(&CLASS_CACHE);
        if let Some(class) = cache.get(&(device as usize)) {
            return *class;
        }
        // GetCapabilities 在 ANSI 與 Unicode 介面的槽位與簽名相同。
        let mut caps = DIDEVCAPS { dwSize: size_of::<DIDEVCAPS>() as u32, ..Default::default() };
        let kind = match IDirectInputDevice8W::from_raw_borrowed(&device).map(|d| d.GetCapabilities(&mut caps)) {
            Some(Ok(())) => match caps.dwDevType & 0xff {
                DI8DEVTYPE_MOUSE => DeviceClass::Mouse(PointerLayout::survey(device)),
                DI8DEVTYPE_KEYBOARD => DeviceClass::Keyboard,
                _ => DeviceClass::Other,
            },
            _ => DeviceClass::Other,
        };
        log!(
            "dinput device {device:p}: {kind:?} (type {:#x}, {} axes, {} buttons)",
            caps.dwDevType,
            caps.dwAxes,
            caps.dwButtons
        );
        cache.insert(device as usize, kind);
        kind
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DirectInput 鍵盤的鍵以 `DIK_` 代碼表示，換算成按鍵訊息的命名：數字 1
    /// （DIK_1），以及分左右的 Alt（DIK_LMENU、DIK_RMENU：擴充鍵，帶 0x80）。
    #[test]
    fn directinput_codes_map_to_message_keys() {
        assert_eq!(virtual_key_for(0x02), 0x31);
        assert_eq!(virtual_key_for(0x38), 0xa4);
        assert_eq!(virtual_key_for(0xb8), 0xa5);
    }

    /// 屬於 YestPlay 的 DirectInput 按下會被扣留至放開，放開本身也扣留；之後該鍵
    /// 歸還遊戲。沒有綁定的鍵永不扣留。
    #[test]
    fn captured_press_is_held_back_until_release() {
        assert!(!key_is_captured(0x03, true), "not bound, not YestPlay's");
        assert!(!key_is_captured(0x03, false));
        CAPTURED_DI_KEYS[0x04].store(true, Ordering::Release);
        assert!(key_is_captured(0x04, true), "held");
        assert!(key_is_captured(0x04, false), "its release kept too");
        assert!(!key_is_captured(0x04, false) && !key_is_captured(0x04, true), "the game's again");
    }

    #[test]
    fn out_of_range_key_codes_are_never_captured() {
        assert!(!key_is_captured(KEY_STATE_BYTES, true));
        assert!(!key_is_captured(KEY_STATE_BYTES, false));
        assert!(!key_is_captured(u32::MAX, true));
        assert!(!key_is_captured(u32::MAX, false));
    }

    #[test]
    fn each_press_counts_once_regardless_of_frame_count() {
        let was_down = AtomicBool::new(false);
        let frames = [false, true, true, false, false, true, false, true, true, true, false];
        let presses: Vec<bool> = frames.iter().map(|&down| newly_down(&was_down, down)).collect();
        assert_eq!(presses.iter().filter(|&&pressed| pressed).count(), 3);
        assert_eq!(presses, [false, true, false, false, false, true, false, true, false, false, false]);
    }

    #[test]
    fn buffered_mouse_moves_cursor_from_buffered_reads_alone() {
        let now = Instant::now();
        // 從未被緩衝讀取（遊戲只以即時方式讀）：即時讀取移動游標。
        assert!(immediate_may_move(None, now));
        // 一幀前剛被緩衝讀取（ETS2，同時 TruckersMP 以即時方式讀）：即時移動捨棄。
        assert!(!immediate_may_move(Some(now - Duration::from_millis(16)), now));
        // 一段時間沒有緩衝讀取（遊戲已停用該方式）：重新採用即時移動。
        assert!(immediate_may_move(Some(now - BUFFERED_FRESHNESS), now));
        // 邊界：新鮮期未滿仍捨棄，恰好屆滿即採用。
        assert!(!immediate_may_move(Some(now), now + Duration::from_millis(499)));
        assert!(immediate_may_move(Some(now), now + BUFFERED_FRESHNESS));
    }

    #[test]
    fn buttons_are_ordered_by_number_wherever_numbering_starts() {
        // ETS2 的滑鼠：軸在 0/4/8、編號 0-2，按鈕在搖桿式格式中由 3 起編號。
        let button = |offset, number: u32| (offset, GUID_Button, (number << 8) | 0x04);
        let entries = [
            (0, GUID_XAxis, 0x001),
            (4, GUID_YAxis, 0x101),
            (8, GUID_ZAxis, 0x201),
            button(49, 4),
            button(48, 3),
            button(50, 5),
            button(51, 6),
        ];
        let layout = PointerLayout::build_from_entries(&entries);
        assert_eq!((layout.axis_x, layout.axis_y, layout.wheel_axis), (Some(0), Some(4), Some(8)));
        assert_eq!(layout.button_offsets, [Some(48), Some(49), Some(50)]);
    }

    #[test]
    fn layout_edge_cases_last_axis_wins_and_extra_buttons_drop() {
        // 同一軸出現兩次：後者覆蓋前者。按鈕多於三個：只取編號最小的三個；
        // 編號相同時位移小者先。
        let button = |offset, number: u32| (offset, GUID_Button, (number << 8) | 0x04);
        let entries = [
            (0, GUID_XAxis, 0x001),
            (16, GUID_XAxis, 0x001),
            button(30, 5),
            button(20, 5),
            button(40, 6),
            button(50, 7),
        ];
        let layout = PointerLayout::build_from_entries(&entries);
        assert_eq!(layout.axis_x, Some(16));
        assert_eq!(layout.button_offsets, [Some(20), Some(30), Some(40)]);
        assert_eq!(PointerLayout::build_from_entries(&[]), PointerLayout::default());
    }

    /// 緩衝事件在 DirectInput 中的佈局：位移、數值，其後（完整結構）是時間、
    /// 序號與應用程式資料。
    fn make_event_bytes(list: &[(u32, u32)], size: usize) -> Vec<u8> {
        let mut bytes = vec![0xee; list.len() * size];
        for (index, (offset, value)) in list.iter().enumerate() {
            bytes[index * size..index * size + 4].copy_from_slice(&offset.to_le_bytes());
            bytes[index * size + 4..index * size + 8].copy_from_slice(&value.to_le_bytes());
            // 把其餘位元組標記起來，方便核對搬移後的事件是否完整。
            for byte in &mut bytes[index * size + 8..(index + 1) * size] {
                *byte = index as u8;
            }
        }
        bytes
    }

    #[test]
    fn kept_events_pack_to_front_in_order_and_whole() {
        for size in [16, 20, 24] {
            let mut data = make_event_bytes(&[(0, 5), (12, 0x80), (4, 7), (12, 0)], size);
            let kept = filter_events_in_place(&mut data, size, |offset, _| offset == 12);
            assert_eq!(kept, 2);
            // 兩件按鈕事件搬到前端，結構其餘部分完整跟隨。
            assert_eq!(&data[0..8], &[12, 0, 0, 0, 0x80, 0, 0, 0]);
            assert!(data[8..size].iter().all(|&byte| byte == 1));
            assert_eq!(&data[size..size + 8], &[12, 0, 0, 0, 0, 0, 0, 0]);
            assert!(data[size + 8..2 * size].iter().all(|&byte| byte == 3));
        }
        let mut none = make_event_bytes(&[(0, 1)], 16);
        assert_eq!(filter_events_in_place(&mut none, 16, |_, _| false), 0);
        assert_eq!(filter_events_in_place(&mut [], 16, |_, _| true), 0);
    }

    #[test]
    fn filtering_with_minimum_event_size_and_keeping_all() {
        // 事件恰好只有頭部大小（8 位元組）：全保留時內容原封不動。
        let mut data = make_event_bytes(&[(0, 5), (4, 0x80)], EVENT_PREFIX_BYTES);
        let original = data.clone();
        assert_eq!(filter_events_in_place(&mut data, EVENT_PREFIX_BYTES, |_, _| true), 2);
        assert_eq!(data, original);
        // 只保留第二件：它被壓到前端。
        assert_eq!(filter_events_in_place(&mut data, EVENT_PREFIX_BYTES, |offset, _| offset == 4), 1);
        assert_eq!(&data[0..8], &[4, 0, 0, 0, 0x80, 0, 0, 0]);
    }

    #[test]
    fn button_held_before_screen_use_still_releases_to_game() {
        let left = Some(PointerPart::Button(0));
        let mut held: u8 = 0;
        // 駕駛中：遊戲收到全部事件，並見到左鍵按下。
        assert!(event_reaches_game(Some(PointerPart::AxisX), false, false, &mut held));
        assert!(event_reaches_game(left, true, false, &mut held));
        // 然後按下互動鍵：移動與新的按下歸畫面……
        assert!(!event_reaches_game(Some(PointerPart::AxisX), false, true, &mut held));
        assert!(!event_reaches_game(Some(PointerPart::Button(1)), true, true, &mut held));
        // ……但左鍵的放開仍送達遊戲，且只送一次。
        assert!(event_reaches_game(left, false, true, &mut held));
        assert!(!event_reaches_game(left, true, true, &mut held));
        assert!(!event_reaches_game(left, false, true, &mut held));
        // 右鍵是在畫面上按下的：它的放開也歸畫面。
        assert!(!event_reaches_game(Some(PointerPart::Button(1)), false, true, &mut held));
        assert_eq!(held, 0);
    }

    #[test]
    fn non_button_events_follow_interaction_state() {
        let mut held: u8 = 0;
        for part in [None, Some(PointerPart::AxisY), Some(PointerPart::Wheel)] {
            assert!(event_reaches_game(part, true, false, &mut held));
            assert!(!event_reaches_game(part, true, true, &mut held));
            assert!(!event_reaches_game(part, false, true, &mut held));
        }
        assert_eq!(held, 0);
    }

    #[test]
    fn buttons_recognised_by_type_when_guid_is_absent() {
        let layout = PointerLayout::build_from_entries(&[(12, GUID::zeroed(), 0x0c)]);
        assert_eq!(layout.button_offsets, [Some(12), None, None]);
    }

    #[test]
    fn parts_found_wherever_format_places_them() {
        // 按鈕在前、軸在後的格式，與 DirectInput 自家的排法不同。
        let layout = PointerLayout {
            axis_x: Some(8),
            axis_y: Some(12),
            wheel_axis: Some(16),
            button_offsets: [Some(0), Some(1), None],
        };
        assert_eq!(layout.part_at(8), Some(PointerPart::AxisX));
        assert_eq!(layout.part_at(16), Some(PointerPart::Wheel));
        assert_eq!(layout.part_at(1), Some(PointerPart::Button(1)));
        assert_eq!(layout.part_at(2), None);
        assert_eq!(PointerLayout::default().part_at(0), None);
    }
}
