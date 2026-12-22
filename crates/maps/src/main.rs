//! 地圖建置子程序（`yestplay-maps.exe`）：主程式每次只要求它建一幅地圖，
//! 並讓它在獨立程序中完成（見 `yestplay_setup::map_builder`）。要求以一行
//! JSON 經標準輸入送入，進度與結果逐行以 JSON 經標準輸出回報；若程序因
//! panic、原生崩潰或記憶體不足等未預期原因結束，訊息寫往標準錯誤，
//! 由主程式保留在其記錄中。
//!
//! 記憶體配置器在程序啟動、尚未有任何配置之前便已定下（[`StartupAllocator`]）：
//! 主程式要求加速建置時（`YESTPLAY_MAP_ALLOCATOR=mimalloc`）用 mimalloc，
//! 否則用 Windows 本身的配置器。程序一生只用啟動時選定的那一個，因為
//! 某配置器給出的記憶體只能交回給它本身。

use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write as _;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicU8, Ordering};

use yestplay_setup::map_builder::{self, ALLOCATOR_VARIABLE, Failure, MIMALLOC, Request, Said};
use yestplay_shared::crash;
use windows::Win32::Storage::FileSystem::{FlushFileBuffers, WriteFile};
use windows::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter};
use windows::Win32::System::Environment::GetEnvironmentVariableW;
use windows::core::PCWSTR;

// ---------------------------------------------------------------------------
// 啟動時選定的配置器
// ---------------------------------------------------------------------------

/// 配置器選擇的編碼：尚未決定。
const PICK_UNDECIDED: u8 = 0;
/// 配置器選擇的編碼：Windows 本身的配置器。
const PICK_SYSTEM: u8 = 1;
/// 配置器選擇的編碼：mimalloc。
const PICK_MIMALLOC: u8 = 2;

/// 本程序啟動時定下的配置器選擇，編碼見上方三個常數。
static ALLOCATOR_PICK: AtomicU8 = AtomicU8::new(PICK_UNDECIDED);

#[global_allocator]
static GLOBAL_ALLOCATOR: StartupAllocator = StartupAllocator;

/// 全域配置器轉接層：把每次配置轉交給啟動時選定的那一個配置器，
/// 程序一生不更換。
struct StartupAllocator;

impl StartupAllocator {
    /// 是否使用 mimalloc；首次呼叫時才讀環境變數並記下結果，之後沿用。
    fn uses_mimalloc() -> bool {
        let pick = match ALLOCATOR_PICK.load(Ordering::Acquire) {
            PICK_UNDECIDED => {
                let decided = if env_equals(ALLOCATOR_VARIABLE, MIMALLOC) {
                    PICK_MIMALLOC
                } else {
                    PICK_SYSTEM
                };
                ALLOCATOR_PICK.store(decided, Ordering::Release);
                decided
            }
            already => already,
        };
        pick == PICK_MIMALLOC
    }
}

/// 把環境變數名稱編成寬字元陣列，最多取 63 個單位，末尾至少留一個零作結尾。
/// 全程不配置記憶體，因為讀取時配置器尚未選定。
fn encode_variable_name(name: &str) -> [u16; 64] {
    let mut wide = [0u16; 64];
    for (slot, unit) in wide.iter_mut().zip(name.encode_utf16().take(63)) {
        *slot = unit;
    }
    wide
}

/// 環境變數 `name` 的值是否恰好等於 `value`；讀取過程不配置任何記憶體。
fn env_equals(name: &str, value: &str) -> bool {
    let wide_name = encode_variable_name(name);
    let mut found = [0u16; 64];
    // SAFETY: `wide_name` 以零結尾（至少留了一個零單位），`found` 是呼叫
    // 寫入的本地陣列。
    let length = (unsafe { GetEnvironmentVariableW(PCWSTR(wide_name.as_ptr()), Some(&mut found)) }) as usize;
    length < found.len() && found[..length].iter().copied().eq(value.encode_utf16())
}

// SAFETY: 每次呼叫都轉交給首次配置前選定、其後不更換的那一個配置器，
// 因此記憶體只會交回給給出它的配置器；兩個配置器本身都是健全的
// GlobalAlloc，呼叫時原樣傳入呼叫者的引數。
unsafe impl GlobalAlloc for StartupAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: 依 GlobalAlloc 的約定，原樣轉交。
        unsafe {
            if Self::uses_mimalloc() {
                mimalloc::MiMalloc.alloc(layout)
            } else {
                System.alloc(layout)
            }
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: 依 GlobalAlloc 的約定，原樣轉交。
        unsafe {
            if Self::uses_mimalloc() {
                mimalloc::MiMalloc.alloc_zeroed(layout)
            } else {
                System.alloc_zeroed(layout)
            }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: 依 GlobalAlloc 的約定，轉交給給出 `ptr` 的那個配置器。
        unsafe {
            if Self::uses_mimalloc() {
                mimalloc::MiMalloc.dealloc(ptr, layout)
            } else {
                System.dealloc(ptr, layout)
            }
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: 依 GlobalAlloc 的約定，轉交給給出 `ptr` 的那個配置器。
        unsafe {
            if Self::uses_mimalloc() {
                mimalloc::MiMalloc.realloc(ptr, layout, new_size)
            } else {
                System.realloc(ptr, layout, new_size)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// panic 記錄
// ---------------------------------------------------------------------------

/// 建置期間最近一次 panic 本身的訊息與位置（`at file:line`）。建置執行緒
/// panic 時，等待它的執行緒也會 panic，而 `catch_unwind` 只拿到後者的
/// payload（"a scoped thread panicked"），說不出真正出錯之處。記錄最近
/// 一次而非第一次：某些檔案讀取器的 panic 已被守衛攔下（該檔案報錯、
/// 其 mod 被略過）而建置繼續，先前那次未必是令建置結束的原因。
static RECORDED_PANIC: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// 等待執行緒 panic 時的 payload：永遠不是真正出錯之處。
const WAITING_THREAD_PANIC: &str = "a scoped thread panicked";

/// 從 panic payload 取出文字訊息（`&str` 或 `String` 兩種形式），
/// 其他型別則回傳 `None`。
fn payload_text(payload: &(dyn std::any::Any + Send)) -> Option<String> {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
}

/// 安裝 panic hook：把每次 panic 的訊息記入 [`RECORDED_PANIC`]（等待
/// 執行緒的那種除外），其後仍交回 Rust 原本的 hook 寫往標準錯誤。
fn install_panic_recorder() {
    let rust_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(message) = payload_text(info.payload()).filter(|text| text != WAITING_THREAD_PANIC) {
            let at = info
                .location()
                .map_or(String::new(), |at| format!(", at {}:{}", at.file(), at.line()));
            *RECORDED_PANIC.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
                Some(format!("{message}{at}"));
        }
        rust_hook(info);
    }));
}

/// 建置以 panic 結束時，用甚麼話向主程式交代：優先用記錄下來的最近一次
/// panic 原文（結束建置的那次可能只是等待執行緒的 panic），其次用
/// `catch_unwind` 拿到的 payload，兩者皆無則用一句籠統的說法。
fn describe_build_panic(panic: &Box<dyn std::any::Any + Send>) -> Said {
    let what = RECORDED_PANIC
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .or_else(|| payload_text(&**panic))
        .unwrap_or_else(|| "an error YestPlay didn't expect".into());
    Said::Failed(Failure::Error { error: format!("YestPlay couldn't make it ({what})") })
}

// ---------------------------------------------------------------------------
// 主流程
// ---------------------------------------------------------------------------

/// 從標準輸入讀入一行 JSON 要求；讀不到或解析不了便直接結束程序。
fn read_request() -> Request {
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).is_err() {
        abort_with("no request on the standard input");
    }
    serde_json::from_str(&line).unwrap_or_else(|error| abort_with(&format!("not a request: {error}")))
}

fn main() {
    install_crash_reporter();
    install_panic_recorder();
    let request = read_request();
    // 加速建置：用盡所有執行緒，並在記憶體容許時同時繪製更多內容
    // （與主程式自行建置時的做法相同）。守衛須活到建置結束。
    let _effort = request.fast.then(|| {
        let total = physical_memory_bytes().unwrap_or(0);
        yestplay_mapdata::threads::Effort::full(yestplay_mapdata::threads::room_on(total, available_memory_bytes))
    });
    let mut out = std::io::stdout().lock();
    let mut report = |said: Said| {
        let _ = serde_json::to_writer(&mut out, &said);
        let _ = out.write_all(b"\n");
        let _ = out.flush();
    };
    // 建置期間 panic 視為建置失敗，並把原因一併說出（與主程式自行建置時
    // 的交代方式相同）：若讓程序就此結束，主程式只能說出 Rust 最後寫的
    // 一行「note: run with `RUST_BACKTRACE=1`…」，真正的 panic 反而在其上。
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        map_builder::build(&request, None, &mut report, &process_private_bytes)
    }));
    let ended = outcome.unwrap_or_else(|panic| describe_build_panic(&panic));
    report(ended);
}

/// 在標準錯誤說明原因後結束程序，結束碼為 2。
fn abort_with(why: &str) -> ! {
    eprintln!("yestplay-maps: {why}");
    std::process::exit(2)
}

// ---------------------------------------------------------------------------
// 記憶體查詢
// ---------------------------------------------------------------------------

/// 本程序佔用的私有記憶體（位元組）。
fn process_private_bytes() -> Option<u64> {
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut counters =
        PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    // SAFETY: `counters` 是已設定大小的本地結構，大小表明它按較大的
    // 形式讀取。
    unsafe {
        GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(), counters.cb)
    }
    .ok()?;
    Some(counters.PrivateUsage as u64)
}

/// 向 Windows 查詢目前的記憶體狀態；查詢失敗則回傳 `None`。
fn query_memory_status() -> Option<windows::Win32::System::SystemInformation::MEMORYSTATUSEX> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `status` 是已設定大小的本地結構，符合呼叫要求。
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status)
}

/// 電腦目前可用的記憶體（位元組）：取可用實體記憶體與 Windows 尚可借出
/// 之量兩者中較小者，因為超出後者時配置便會失敗，與前者無關。
fn available_memory_bytes() -> Option<u64> {
    let status = query_memory_status()?;
    Some(status.ullAvailPhys.min(status.ullAvailPageFile))
}

/// 電腦的實體記憶體總量（位元組）。
fn physical_memory_bytes() -> Option<u64> {
    let status = query_memory_status()?;
    Some(status.ullTotalPhys)
}

// ---------------------------------------------------------------------------
// 原生崩潰報告
// ---------------------------------------------------------------------------

/// 安裝原生崩潰處理：崩潰時在標準錯誤留下一行說明（主程式會保留在其
/// 記錄中），寫明崩潰是甚麼、發生在哪一方的程式碼中。
fn install_crash_reporter() {
    // SAFETY: `report_native_crash` 是本執行檔自身的函數，程序一生有效。
    unsafe {
        SetUnhandledExceptionFilter(Some(report_native_crash));
    }
}

/// # Safety
/// 由 Windows 在程序即將失敗時以例外指標呼叫：不得上鎖，不得配置記憶體。
unsafe extern "system" fn report_native_crash(info: *const EXCEPTION_POINTERS) -> i32 {
    /// Windows 的 `EXCEPTION_CONTINUE_SEARCH`：交回其本身的處理（程序結束）。
    const CONTINUE_SEARCH: i32 = 0;
    // SAFETY: Windows 傳入的例外指標只作讀取；標準錯誤只寫一次。
    unsafe {
        if let Some(record) = info.as_ref().and_then(|info| info.ExceptionRecord.as_ref())
            && let Ok(stderr) = GetStdHandle(STD_ERROR_HANDLE)
        {
            let mut line = crash::Line::new();
            let _ = line.write_str("yestplay-maps crashed: ");
            crash::describe(record, &mut line);
            let _ = line.write_str("\n");
            let _ = WriteFile(stderr, Some(line.as_bytes()), None, None);
            let _ = FlushFileBuffers(stderr);
        }
    }
    CONTINUE_SEARCH
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_variable_without_memory() {
        // SAFETY: 測試自身的程序，變數在任何讀取之前設定。
        unsafe { std::env::set_var("YESTPLAY_TEST_VARIABLE", "mimalloc") };
        assert!(env_equals("YESTPLAY_TEST_VARIABLE", "mimalloc"));
        assert!(!env_equals("YESTPLAY_TEST_VARIABLE", "mimallo"));
        assert!(!env_equals("YESTPLAY_TEST_MISSING", "mimalloc"));
    }
}

#[cfg(test)]
mod panic_tests {
    use super::*;

    #[test]
    fn a_panic_on_a_builds_thread_is_said_in_its_own_words() {
        install_panic_recorder();
        // 先有一次被攔下處理的 panic（受守衛的檔案讀取器）：不應成為
        // 建置結束時的交代。
        let _ = std::panic::catch_unwind(|| panic!("a guarded reader's"));
        let ended = std::panic::catch_unwind(|| {
            std::thread::scope(|scope| {
                scope.spawn(|| panic!("model 7 can't be read"));
            });
        });
        let panic = ended.expect_err("the scope ends with the thread's panic");
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"a scoped thread panicked"), "all catch_unwind is given");
        let last = RECORDED_PANIC.lock().unwrap().clone().expect("the panic kept");
        assert!(last.starts_with("model 7 can't be read, at "), "{last}");
        assert!(last.contains("main.rs:"), "{last}");
    }
}
