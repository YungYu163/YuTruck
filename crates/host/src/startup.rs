//! 啟動計時：啟動過程每個階段只記錄一次（經 `log.rs` 輸出，開發時到主控台、
//! 正式版到程式日誌），附本地時間與程序啟動至今的毫秒數，用來看出慢啟動耗在哪裡。
//! 以印出時間的方式啟動 `npm run dev`（PowerShell：
//! `Get-Date -Format HH:mm:ss.fff; npm run dev`），與第一行之間的落差
//! 就是開發伺服器與程式之前的建置時間。

use std::collections::HashSet;
use std::sync::Mutex;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTimeAsFileTime};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

/// 已記錄過的階段名稱；同一階段只印第一次。
static 已記錄階段: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// 首次到達某階段時印出該階段與時間；同名階段其後呼叫不做任何事。
pub fn mark(stage: &str) {
    if !首次到達(stage) {
        return;
    }
    // 安全前提：單純查詢目前時間。
    let 現在 = unsafe { GetLocalTime() };
    let 已運行 = 程序運行時間毫秒().map_or_else(|| "?".to_owned(), |毫秒| 毫秒.to_string());
    log!(
        "[startup] {:02}:{:02}:{:02}.{:03}  +{已運行:>5} ms  {stage}",
        現在.wHour,
        現在.wMinute,
        現在.wSecond,
        現在.wMilliseconds
    );
}

/// 標記階段並回報是否為首次；鎖中毒時取回內部資料繼續（與原行為相同）。
fn 首次到達(stage: &str) -> bool {
    let mut 已記錄 = 已記錄階段.lock().unwrap_or_else(|錯誤| 錯誤.into_inner());
    已記錄.get_or_insert_with(HashSet::new).insert(stage.to_owned())
}

/// 本程序建立至今的毫秒數；取不到程序時間時回傳 `None`。
fn 程序運行時間毫秒() -> Option<u64> {
    let (mut 建立, mut 結束, mut 核心, mut 使用者) = Default::default();
    // 安全前提：查詢本程序自己的時間，寫入本地變數。
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut 建立, &mut 結束, &mut 核心, &mut 使用者) }.ok()?;
    // 安全前提：單純查詢目前時間。
    let 現在 = unsafe { GetSystemTimeAsFileTime() };
    Some(檔案時間刻度(現在).saturating_sub(檔案時間刻度(建立)) / 10_000)
}

/// FILETIME 以 100 奈秒為單位計數；把高低兩半合成完整刻度。
fn 檔案時間刻度(時間: FILETIME) -> u64 {
    (u64::from(時間.dwHighDateTime) << 32) | u64::from(時間.dwLowDateTime)
}
