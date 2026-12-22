//! 應用程式日誌：每一行同時印出（開發時的主控台）並寫入
//! `Documents\YestPlay\logs\app.log`，與插件的 `plugin.log` 並列，每次啟動重新建立。
//! 正式版沒有主控台，沒有這個檔案的話，主機的訊息（服務失敗、找不到遊戲記憶體等）
//! 便會遺失。Documents 拒絕寫入時改存自家資料夾，並在日誌中說明原因。
//! 上一次執行的日誌保留為 `app.old.log`，避免玩家在程式關閉後重新開啟，
//! 送來的是新一輪日誌而非出事那一輪。第一行是版本號，原生崩潰會是最後一行。
//! 日誌絕不記錄玩家的帳戶或遊玩內容，只記錯誤與耗時。

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};

use yestplay_shared::crash;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{FlushFileBuffers, WriteFile};
use windows::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, SetStdHandle};
use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter};
use windows::Win32::System::SystemInformation::GetLocalTime;

static LOG_FILE: Mutex<Option<File>> = Mutex::new(None);

static LOG_PLACE: OnceLock<PathBuf> = OnceLock::new();

static CRASH_HANDLE: AtomicIsize = AtomicIsize::new(0);

const PREVIOUS_LOG: &str = "app.old.log";

/// 日誌存放位置：`Documents\YestPlay\logs`；找不到 Documents 時為 `None`。
pub fn dir() -> Option<PathBuf> {
    Some(yestplay_setup::places::documents()?.join("YestPlay").join("logs"))
}

/// Documents 拒絕寫入時的後備位置：自家資料夾（`%LOCALAPPDATA%\app.yestplay`），
/// 瀏覽器與地圖都在那裡，程式能運行便能寫入。勒索軟件防護曾令遊戲能寫
/// Documents 而本程式不能，結果沒有日誌也沒有原因，故設此後備。
fn reserve_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("app.yestplay").join("logs"))
}

/// 本輪 `app.log` 的位置（供「關於」頁顯示）；到處都建不了時為 `None`。
pub fn place() -> Option<&'static Path> {
    LOG_PLACE.get().map(PathBuf::as_path)
}

/// 啟動日誌檔（清空重建）：先試 Documents，被拒則改用自家資料夾並說明原因。
/// 第一行寫版本號；兩處都寫不了便只印出。任何執行緒的 panic 與原生崩潰都會記下。
pub fn init() {
    install_panic_hook();
    let (made, refused) = open_log(dir(), reserve_dir());
    let Some((file, path)) = made else { return };
    let handle = file.as_raw_handle() as isize;
    *lock_log() = Some(file);
    let _ = LOG_PLACE.set(path);
    write(&format!("YestPlay {}", env!("CARGO_PKG_VERSION")));
    if let Some(refused) = refused {
        write(&format!("the log is kept here, as {refused}"));
    }
    arm_crash_capture(handle);
}

/// 把原生崩潰記進日誌：非 Rust panic 的崩潰會即時結束程式且不留訊息，
/// 故安裝 Windows 的未處理例外篩選器；堆疊溢出與記憶體不足的最後訊息
/// 寫往標準錯誤，正式版（無主控台）把標準錯誤指向日誌檔。
fn arm_crash_capture(handle: isize) {
    CRASH_HANDLE.store(handle, Ordering::Release);
    // SAFETY: 篩選器函數在進程存續期間一直有效；只在沒有標準錯誤時才把
    // 標準錯誤改指向日誌檔句柄，該檔案永不釋放。
    unsafe {
        SetUnhandledExceptionFilter(Some(crash_filter));
        let console = GetStdHandle(STD_ERROR_HANDLE).is_ok_and(|current| !current.is_invalid() && !current.0.is_null());
        if !console {
            let _ = SetStdHandle(STD_ERROR_HANDLE, HANDLE(handle as *mut core::ffi::c_void));
        }
    }
}

/// Windows 對未捕捉例外的最後處理：把崩潰一行寫入日誌，再交回 Windows 處理。
/// 進程正在失敗，故不取鎖、不配置記憶體。
///
/// # Safety
/// 由 Windows 以例外指標呼叫。
unsafe extern "system" fn crash_filter(info: *const EXCEPTION_POINTERS) -> i32 {
    const CONTINUE_SEARCH: i32 = 0;
    let handle = CRASH_HANDLE.load(Ordering::Acquire);
    // SAFETY: 例外指標由 Windows 提供，只作讀取；句柄是日誌檔的，只寫過一次。
    unsafe {
        if handle == 0 || info.is_null() || (*info).ExceptionRecord.is_null() {
            return CONTINUE_SEARCH;
        }
        let now = GetLocalTime();
        let mut line = crash::Line::new();
        let _ = write!(
            line,
            "{:02}:{:02}:{:02}.{:03}  YestPlay crashed: ",
            now.wHour, now.wMinute, now.wSecond, now.wMilliseconds
        );
        crash::describe(&*(*info).ExceptionRecord, &mut line);
        let _ = line.write_str("\n");
        let file = HANDLE(handle as *mut core::ffi::c_void);
        let _ = WriteFile(file, Some(line.as_bytes()), None, None);
        let _ = FlushFileBuffers(file);
    }
    CONTINUE_SEARCH
}

/// 在 `dir` 新建 `app.log`，被拒則改用 `fallback`，並回報被拒的原因。
fn open_log(dir: Option<PathBuf>, fallback: Option<PathBuf>) -> (Option<(File, PathBuf)>, Option<String>) {
    let refused = match &dir {
        Some(dir) => match create_log_file(dir) {
            Ok(made) => return (Some(made), None),
            Err(e) => format!("{} couldn't be written: {e}", dir.display()),
        },
        None => "the Documents folder wasn't found".to_string(),
    };
    (fallback.and_then(|fallback| create_log_file(&fallback).ok()), Some(refused))
}

/// 新建 `dir\app.log`（連同資料夾），上一輪的改名保留。
fn create_log_file(dir: &Path) -> std::io::Result<(File, PathBuf)> {
    fs::create_dir_all(dir)?;
    let path = dir.join("app.log");
    if path.is_file() {
        let _ = fs::rename(&path, dir.join(PREVIOUS_LOG));
    }
    Ok((File::create(&path)?, path))
}

/// 把每個 panic 記進日誌：哪個執行緒、內容與位置、呼叫堆疊；同時照舊印出。
fn install_panic_hook() {
    let printed = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let backtrace = std::backtrace::Backtrace::force_capture();
        write(&format!("panic in thread {}: {info}\n{backtrace}", thread.name().unwrap_or("unnamed")));
        printed(info);
    }));
}


/// 取得日誌檔的鎖；若先前有執行緒在持鎖時 panic，照樣取回檔案繼續寫。
fn lock_log() -> std::sync::MutexGuard<'static, Option<File>> {
    LOG_FILE.lock().unwrap_or_else(|e| e.into_inner())
}

/// 目前本地時間的時分秒字串，格式與日誌每一行開頭相同。
fn clock_text() -> String {
    // SAFETY: 只是查詢目前時間，不涉及任何指標。
    let now = unsafe { GetLocalTime() };
    format!("{:02}:{:02}:{:02}.{:03}", now.wHour, now.wMinute, now.wSecond, now.wMilliseconds)
}

/// 印出一行，並連同時間寫入日誌。
pub fn write(line: &str) {
    println!("{line}");
    let mut file = lock_log();
    if let Some(file) = file.as_mut() {
        let _ = writeln!(file, "{}  {line}", clock_text());
    }
}

#[macro_export]
/// 以 `format!` 的寫法記錄一行日誌。
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(&format!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    static SERIAL_TESTS: Mutex<()> = Mutex::new(());

    const CRASH_CASE: &str = "log::tests::keeps_a_native_crash_and_rusts_last_words_in_the_file";

    #[test]
    fn keeps_a_native_crash_and_rusts_last_words_in_the_file() {
        if let (Ok(how), Ok(path)) = (std::env::var("YESTPLAY_CRASH_TEST"), std::env::var("YESTPLAY_CRASH_LOG")) {
            end_process_here(&how, Path::new(&path));
        }
        let dir = std::env::temp_dir().join(format!("yestplay-log-crash-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ways = [
            ("access", "YestPlay crashed: access violation (0xC0000005) at "),
            ("overflow", "has overflowed its stack"),
            ("memory", "memory allocation of 70368744177664 bytes failed"),
        ];
        for (how, said) in ways {
            let path = dir.join(format!("{how}.log"));
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", CRASH_CASE, "--nocapture", "--test-threads=1"])
                .env("YESTPLAY_CRASH_TEST", how)
                .env("YESTPLAY_CRASH_LOG", &path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(!status.success(), "{how}: it didn't end");
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains(said), "{how}: not in the log: {text}");
        }
        let access = fs::read_to_string(dir.join("access.log")).unwrap();
        assert!(access.contains(".exe+0x") && access.contains(", writing 0x0000000000000010"), "{access}");
        fs::remove_dir_all(dir).unwrap();
    }

    fn end_process_here(how: &str, path: &Path) -> ! {
        let file = File::create(path).unwrap();
        let handle = file.as_raw_handle() as isize;
        *LOG_FILE.lock().unwrap() = Some(file);
        // SAFETY: 把本進程的標準錯誤設為無，模擬正式版（無主控台）的狀態。
        unsafe {
            let _ = SetStdHandle(STD_ERROR_HANDLE, HANDLE::default());
        }
        arm_crash_capture(handle);
        match how {
            // SAFETY: 並不安全——刻意寫入不存在的位址，模擬崩潰。
            "access" => unsafe { std::ptr::without_provenance_mut::<u8>(0x10).write_volatile(1) },
            "overflow" => {
                #[allow(unconditional_recursion)]
                fn deeper(depth: u64) -> u64 {
                    std::hint::black_box([depth; 64]);
                    deeper(depth + 1) + 1
                }
                deeper(0);
            }
            _ => {
                let layout = std::alloc::Layout::from_size_align(1 << 46, 1).unwrap();
                std::alloc::handle_alloc_error(layout);
            }
        }
        unreachable!("{how} didn't end the process")
    }

    #[test]
    fn keeps_a_panic_in_the_file_with_its_thread_and_place() {
        let _turn = SERIAL_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("yestplay-log-panic-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        *LOG_FILE.lock().unwrap() = Some(File::create(&path).unwrap());
        install_panic_hook();
        let thread = std::thread::Builder::new().name("yestplay-test".into()).spawn(|| panic!("a test's panic"));
        assert!(thread.unwrap().join().is_err());
        drop(std::panic::take_hook());
        *LOG_FILE.lock().unwrap() = None;
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("panic in thread yestplay-test: "), "not logged: {text}");
        assert!(text.contains("a test's panic"), "no message: {text}");
        assert!(text.contains("log.rs:"), "no place: {text}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_the_log_in_documents_when_it_can() {
        let root = std::env::temp_dir().join(format!("yestplay-log-documents-test-{}", std::process::id()));
        let (documents, fallback) = (root.join("Documents").join("logs"), root.join("fallback"));
        let (made, refused) = open_log(Some(documents.clone()), Some(fallback.clone()));
        assert_eq!(made.map(|(_, path)| path), Some(documents.join("app.log")));
        assert_eq!(refused, None);
        assert!(!fallback.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn keeps_the_log_in_its_own_folder_saying_why_when_documents_refuses() {
        let root = std::env::temp_dir().join(format!("yestplay-log-refused-test-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("Documents"), "").unwrap();
        let (documents, fallback) = (root.join("Documents").join("logs"), root.join("fallback"));
        let (made, refused) = open_log(Some(documents.clone()), Some(fallback.clone()));
        let (mut file, path) = made.expect("no log in the fallback");
        assert_eq!(path, fallback.join("app.log"));
        writeln!(file, "a line").unwrap();
        drop(file);
        assert_eq!(fs::read_to_string(&path).unwrap(), "a line\n");
        let refused = refused.unwrap();
        assert!(refused.starts_with(&format!("{} couldn't be written: ", documents.display())), "{refused}");
        let (made, refused) = open_log(None, Some(fallback));
        assert!(made.is_some());
        assert_eq!(refused.as_deref(), Some("the Documents folder wasn't found"));
        assert!(open_log(Some(documents.clone()), Some(documents)).0.is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn keeps_the_run_befores_log_beside_this_runs() {
        let dir = std::env::temp_dir().join(format!("yestplay-log-old-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("app.log"), "the run before").unwrap();
        fs::write(dir.join(PREVIOUS_LOG), "the run before that").unwrap();
        let (mut file, path) = create_log_file(&dir).unwrap();
        writeln!(file, "this run").unwrap();
        drop(file);
        assert_eq!(fs::read_to_string(&path).unwrap(), "this run\n");
        assert_eq!(fs::read_to_string(dir.join(PREVIOUS_LOG)).unwrap(), "the run before");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_each_line_in_the_file_with_the_time() {
        let _turn = SERIAL_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("yestplay-log-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        *LOG_FILE.lock().unwrap() = Some(File::create(&path).unwrap());
        log!("route: the navigator wasn't found ({})", "a new game version?");
        *LOG_FILE.lock().unwrap() = None;
        let text = fs::read_to_string(&path).unwrap();
        let line =
            text.lines().find(|line| line.ends_with("  route: the navigator wasn't found (a new game version?)"));
        let line = line.unwrap_or_else(|| panic!("not logged: {text}"));
        assert_eq!(line.as_bytes()[2], b':');
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clock_text_has_the_log_timestamp_shape() {
        let text = clock_text();
        assert_eq!(text.len(), 12, "{text}");
        assert_eq!((text.as_bytes()[2], text.as_bytes()[5], text.as_bytes()[8]), (b':', b':', b'.'));
    }

}
