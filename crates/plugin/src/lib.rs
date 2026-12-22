//! YestPlay SCS SDK 插件（`westplay.dll`）。
//!
//! 由 ETS2/ATS 從 `bin/win_x64/plugins` 載入。遊戲在其主執行緒呼叫
//! `scs_telemetry_init` / `scs_telemetry_shutdown`，同一程序可能呼叫多次
//! （`sdk reload`）。在 TruckersMP 之下，其客戶端亦會把它當作自己的
//! 插件之一載入（`truckersmp_init`：`truckersmp`）。

mod bridge;
mod camera;
mod d3d;
mod frame;
mod hooks;
mod input;
mod keybinds;
mod keyboard;
mod log;
mod mod_mount;
mod navigation;
mod screens;
mod scs;
mod telemetry;
mod truckersmp;
mod typing;

use std::ffi::{CStr, CString};
use std::sync::OnceLock;

use scs::{SCS_LOG_TYPE_MESSAGE, SCS_RESULT_OK, SCS_RESULT_UNSUPPORTED, TelemetryInitParamsV100};

/// 首次載入時 SDK 給的遊戲識別碼（`eut2`、`ats`）：
/// 決定在此屬於 YestPlay 的是哪個遊戲的模組與檔案。
static 遊戲識別碼: OnceLock<String> = OnceLock::new();

/// 遊戲識別碼（[`遊戲識別碼`]；插件載入前為空字串）。
pub fn game_id() -> &'static str {
    遊戲識別碼.get().map_or("", String::as_str)
}

/// 遊戲啟用遙測介面時呼叫的進入點。途中若發生 panic，
/// 遊戲保持原狀（不裝任何掛鉤）並回絕啟用。
///
/// # 安全前提
/// 由遊戲在其主執行緒呼叫，`params` 為已協商 `version` 的有效指標。
#[unsafe(no_mangle)]
pub unsafe extern "system" fn scs_telemetry_init(version: u32, params: *const TelemetryInitParamsV100) -> i32 {
    // 安全前提：如遊戲呼叫本函數的方式（上述約定），故可呼叫初始化。
    let 結果 = hooks::contained("scs_telemetry_init", None, || Some(unsafe { 初始化(version, params) }));
    結果.unwrap_or_else(|| {
        // 安全前提：在遊戲主執行緒、無轉接函數執行中：掛鉤在此建立，
        // 若初始化未走到啟用那步，掛鉤從未開啟。
        unsafe { hooks::remove_all() };
        SCS_RESULT_UNSUPPORTED
    })
}

/// # 安全前提
/// 同 [`scs_telemetry_init`]。
unsafe fn 初始化(version: u32, params: *const TelemetryInitParamsV100) -> i32 {
    // 安全前提：遊戲傳入已協商 `version` 的 `params`（先檢查版本），
    // 在其主執行緒呼叫，其字串與日誌回呼在呼叫期間存活（SDK 約定）；
    // 插件自身的設定（掛鉤、鏡頭搜尋）正是為這一刻而設。
    unsafe {
        if version != scs::SCS_TELEMETRY_VERSION_1_01 && version != scs::SCS_TELEMETRY_VERSION_1_00 {
            return SCS_RESULT_UNSUPPORTED;
        }
        let Some(參數) = params.as_ref() else {
            return SCS_RESULT_UNSUPPORTED;
        };

        log::init();
        let 遊戲名稱 = 讀取C字串(參數.common.game_name);
        let 遊戲編號 = 讀取C字串(參數.common.game_id);
        let _ = 遊戲識別碼.set(遊戲編號.clone());
        let 遊戲版本 = 參數.common.game_version;
        log!(
            "westplay {} loaded: {遊戲名稱} ({遊戲編號}), telemetry game version {}.{}, api {}.{}",
            env!("CARGO_PKG_VERSION"),
            scs::major_version(遊戲版本),
            scs::minor_version(遊戲版本),
            scs::major_version(version),
            scs::minor_version(version),
        );

        telemetry::register(參數);
        camera::locate();
        // YestPlay 的畫面模組，須在遊戲掛載設定檔模組之前就位。
        mod_mount::mount(&遊戲編號);

        let 狀態 = 安裝互動與掛鉤();
        通知遊戲日誌(參數, &狀態);
        SCS_RESULT_OK
    }
}

/// 安裝畫面互動與顯示掛鉤，回傳要寫入遊戲日誌的狀態文字。
/// 畫面互動屬可選功能：沒有它畫面仍可運作，只是不能操作。
///
/// # 安全前提
/// 同 [`初始化`]：在遊戲主執行緒、初始化期間呼叫。
unsafe fn 安裝互動與掛鉤() -> String {
    // 安全前提：呼叫者保證在遊戲主執行緒、初始化期間呼叫（見上）。
    unsafe {
    if let Err(錯誤) = input::install() {
        log!("input hook install failed: {錯誤}");
    }
    if let Err(錯誤) = keyboard::install() {
        log!("keyboard hook install failed: {錯誤}");
    }
    match d3d::install().and_then(|()| hooks::enable_all()) {
        Ok(()) => {
            log!("hooks enabled");
            d3d::note_present_code();
            "hooks installed".to_string()
        }
        Err(錯誤) => {
            log!("hook install failed: {錯誤}");
            format!("hook install failed: {錯誤}")
        }
    }
    }
}

/// 把安裝狀態寫入遊戲自己的日誌（遊戲有提供日誌回呼時）。
///
/// # 安全前提
/// 同 [`初始化`]：參數與其日誌回呼在呼叫期間存活。
unsafe fn 通知遊戲日誌(參數: &TelemetryInitParamsV100, 狀態: &str) {
    // 安全前提：呼叫者保證參數與日誌回呼存活（見上）。
    unsafe {
        if let Some(遊戲日誌) = 參數.common.log
            && let Ok(訊息) = CString::new(format!("[westplay] {狀態}; log: {}", log::log_dir().display()))
        {
            遊戲日誌(SCS_LOG_TYPE_MESSAGE, 訊息.as_ptr());
        }
    }
}

/// 遊戲停用遙測介面時呼叫（`sdk unload` 時亦然）。
///
/// # 安全前提
/// 由遊戲在其主執行緒呼叫，且在 `scs_telemetry_init` 成功之後。
#[unsafe(no_mangle)]
pub unsafe extern "system" fn scs_telemetry_shutdown() {
    // 安全前提：如遊戲呼叫本函數的方式（上述約定），故可呼叫關閉程序。
    hooks::contained("scs_telemetry_shutdown", (), || unsafe { 關閉() });
}

/// # 安全前提
/// 同 [`scs_telemetry_shutdown`]。
unsafe fn 關閉() {
    // 安全前提：在遊戲主執行緒、初始化成功之後；渲染執行緒上仍在執行的
    // 轉接函數會在下方獲得時間返回，之後插件才可卸載。
    unsafe {
        hooks::remove_all();
        d3d::on_unload();
    }
    log!("hooks removed");
    if let Some(橋接) = bridge::get() {
        // 通知主程式遊戲已離開：逐項清零（次序與原行為相同）。
        橋接.plugin.pid.store(0, std::sync::atomic::Ordering::Release);
        橋接.plugin.game.store(0, std::sync::atomic::Ordering::Release);
        橋接.plugin.screen_frame.store(0, std::sync::atomic::Ordering::Release);
        橋接.plugin.cab_frame.store(0, std::sync::atomic::Ordering::Release);
        橋接.plugin.parking_frame.store(0, std::sync::atomic::Ordering::Release);
        橋接.plugin.truck_supported.store(0, std::sync::atomic::Ordering::Release);
        橋接.plugin.screen_layout.store(0, std::sync::atomic::Ordering::Release);
        橋接.plugin.pointer.active.store(0, std::sync::atomic::Ordering::Release);
    }
    // 給仍在轉接函數內的渲染執行緒呼叫時間返回，之後 DLL 才可卸載。
    std::thread::sleep(std::time::Duration::from_millis(100));
    // 日誌執行緒執行的是插件的程式碼：須在插件卸載前停止。
    log::shutdown();
    log!("shutdown");
}

/// 讀取 C 字串的文字（空指標時為空字串）。
///
/// # 安全前提
/// `ptr` 為空指標，或指向呼叫期間存活的以空字元結尾字串。
unsafe fn 讀取C字串(ptr: *const std::ffi::c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    // 安全前提：以空字元結尾的字串，呼叫期間存活（呼叫者的約定）。
    unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
}
