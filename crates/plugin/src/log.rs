//! 外掛程式自己的檔案日誌，落在 `Documents\YestPlay\logs`。
//!
//! SCS 的日誌回呼只能在遊戲主執行緒、SDK 回呼期間使用，渲染執行緒等其他位置
//! 產生的訊息因此一律走這裏。遊戲執行緒只負責把一行文字排進佇列，真正碰
//! 磁碟的是外掛程式專屬的寫入執行緒，免得一次緩慢的寫入拖住遊戲畫面；
//! [`write_file_later`] 的診斷檔案同樣交給它。該執行緒執行的是外掛程式的
//! 程式碼，所以卸載前必須先以 [`shutdown`] 把它停下，之後的訊息改為即時
//! 直寫。
//!
//! 崩潰訊息亦是即時直寫，由例外處理常式 [`vectored_exception_entry`] 在
//! 例外發生當下寫入：遊戲一啟動便關閉時，日誌在外掛程式之後再無下文，
//! 無從得知當時執行的是誰的程式碼（玩家回報，2026-11-06），故不能等佇列。

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use yestplay_shared::crash;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{FlushFileBuffers, WriteFile};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, EXCEPTION_POINTERS, LPTOP_LEVEL_EXCEPTION_FILTER, RemoveVectoredExceptionHandler,
    SetUnhandledExceptionFilter,
};
use windows::Win32::UI::Shell::{FOLDERID_Documents, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

// ---------------------------------------------------------------------------
// 共用狀態：時鐘與日誌目錄
// ---------------------------------------------------------------------------

/// 日誌時間戳的起點，第一次 [`init`]（或第一次寫入）時定下，其後不重設。
static CLOCK_START: OnceLock<Instant> = OnceLock::new();
/// 已解析的日誌目錄，解析一次後沿用。
static CACHED_LOG_DIR: OnceLock<PathBuf> = OnceLock::new();

/// 取鎖；鎖中毒時取回裏面的值繼續用，日誌不因別處的 panic 而停擺。
fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 自時鐘起點至今的秒數；時鐘尚未定下時為 0（崩潰路徑不初始化任何東西）。
fn seconds_since_start() -> f64 {
    CLOCK_START.get().map_or(0.0, |start| start.elapsed().as_secs_f64())
}

/// 一行日誌的完整形狀：靠右對齊、闊九格、三位小數的秒數，空格，再加訊息。
fn stamped_message(seconds: f64, message: &str) -> String {
    format!("[{:>9.3}] {message}", seconds)
}

// ---------------------------------------------------------------------------
// 背景寫入執行緒
// ---------------------------------------------------------------------------

/// 沒有寫入執行緒時（[`init`] 之前、[`shutdown`] 之後）直寫用的日誌檔。
static DIRECT_FILE: Mutex<Option<File>> = Mutex::new(None);
/// 正在運作的寫入執行緒；`None` 表示訊息要直寫或丟棄（視種類而定）。
static WRITER_SLOT: Mutex<Option<WriterThread>> = Mutex::new(None);

/// 延後寫入的檔案：檔名，加上在寫入執行緒上才產生內容的閉包。
type DeferredFile = (&'static str, Box<dyn FnOnce() -> String + Send>);

/// 交給寫入執行緒的一件工作。
enum WorkItem {
    Line(String),
    File(DeferredFile),
}

/// 寫入執行緒本身，以及把工作交給它的通道。
struct WriterThread {
    sender: Sender<WorkItem>,
    handle: JoinHandle<File>,
}

/// 啟動寫入執行緒：它負責寫 `file` 與 `dir` 內的延後檔案，工作全部做完
/// （通道關閉）後把日誌檔交還呼叫者。
fn spawn_writer(dir: PathBuf, file: File) -> std::io::Result<WriterThread> {
    let (sender, inbox) = mpsc::channel::<WorkItem>();
    let handle = std::thread::Builder::new()
        .name("yestplay-log".into())
        .spawn(move || writer_loop(file, dir, inbox))?;
    Ok(WriterThread { sender, handle })
}

/// 寫入執行緒的主迴圈：等一件工作，把當下已排隊的其餘工作一併做完才
/// flush 一次，崩潰時最多遺失 flush 之後才到的內容。通道關閉且佇列
/// 清空後，交還日誌檔。
fn writer_loop(mut file: File, dir: PathBuf, inbox: Receiver<WorkItem>) -> File {
    while let Ok(item) = inbox.recv() {
        execute_work(&mut file, &dir, item);
        while let Ok(next) = inbox.try_recv() {
            execute_work(&mut file, &dir, next);
        }
        let _ = file.flush();
    }
    file
}

/// 在寫入執行緒上執行一件工作；失敗一律靜默，日誌不應反過來影響遊戲。
fn execute_work(file: &mut File, dir: &Path, item: WorkItem) {
    match item {
        WorkItem::Line(line) => {
            let _ = writeln!(file, "{line}");
        }
        WorkItem::File((name, contents)) => {
            let _ = fs::write(dir.join(name), contents());
        }
    }
}

/// 把工作交給寫入執行緒；沒有執行緒（或它已結束）時原物交還。
fn submit_work(item: WorkItem) -> Result<(), WorkItem> {
    match lock_unpoisoned(&WRITER_SLOT).as_ref() {
        Some(writer) => writer.sender.send(item).map_err(|mpsc::SendError(item)| item),
        None => Err(item),
    }
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(&format!($($arg)*)) };
}

/// 重新開始日誌（清空 `plugin.log`），除非已經在運作：遊戲的遙測與
/// TruckersMP 的 SDK 各自啟動外掛程式一次，次序不定，後到的一個不能
/// 清掉先到者已寫的行。[`shutdown`] 之後（`sdk reload`）則重新開始。
pub fn init() {
    if lock_unpoisoned(&WRITER_SLOT).is_some() {
        return;
    }
    CLOCK_START.get_or_init(Instant::now);
    let dir = log_dir();
    let _ = fs::create_dir_all(dir);
    let Ok(file) = OpenOptions::new().create(true).write(true).truncate(true).open(dir.join("plugin.log")) else {
        return;
    };
    install_crash_reporting(&file);
    // 執行緒起不來時，退回直寫模式：先留一份檔案控制代碼的複本。
    let fallback = file.try_clone().ok();
    match spawn_writer(dir.clone(), file) {
        Ok(writer) => *lock_unpoisoned(&WRITER_SLOT) = Some(writer),
        Err(_) => *lock_unpoisoned(&DIRECT_FILE) = fallback,
    }
}

/// 停下寫入執行緒（等已排隊的工作全部寫完）與例外處理常式。兩者執行的
/// 都是外掛程式的程式碼，必須在外掛程式卸載前呼叫。
pub fn shutdown() {
    remove_crash_reporting();
    let writer = lock_unpoisoned(&WRITER_SLOT).take();
    if let Some(WriterThread { sender, handle }) = writer {
        drop(sender);
        if let Ok(file) = handle.join() {
            *lock_unpoisoned(&DIRECT_FILE) = Some(file);
        }
    }
}

/// 寫一行日誌，前面加上自啟動起計的秒數。優先排給寫入執行緒；沒有
/// 執行緒時直寫並即時 flush；連直寫的檔案也沒有時靜默丟棄。
pub fn write(message: &str) {
    let elapsed = CLOCK_START.get_or_init(Instant::now).elapsed();
    let line = stamped_message(elapsed.as_secs_f64(), message);
    let line = match submit_work(WorkItem::Line(line)) {
        Ok(()) => return,
        Err(WorkItem::Line(line)) => line,
        Err(WorkItem::File(_)) => return,
    };
    let mut guard = lock_unpoisoned(&DIRECT_FILE);
    if let Some(file) = guard.as_mut() {
        let _ = writeln!(file, "{line}");
        let _ = file.flush();
    }
}

/// 在寫入執行緒上把 `contents` 產生的內容寫成日誌目錄內的 `name` 檔案。
/// 沒有寫入執行緒時甚麼也不做：這類檔案只是診斷資料，不值得佔用遊戲
/// 執行緒的時間，閉包亦不會被呼叫。
pub fn write_file_later(name: &'static str, contents: impl FnOnce() -> String + Send + 'static) {
    let _ = submit_work(WorkItem::File((name, Box::new(contents))));
}

// ---------------------------------------------------------------------------
// 崩潰即時記錄
// ---------------------------------------------------------------------------

/// 例外處理常式直寫用的日誌檔控制代碼（不取鎖；0 表示沒有），以及令
/// 該控制代碼保持開啟的那份檔案物件。
static CRASH_HANDLE: AtomicIsize = AtomicIsize::new(0);
static CRASH_HANDLE_OWNER: Mutex<Option<File>> = Mutex::new(None);
/// 已註冊的 vectored exception handler（0 表示未註冊）。
static VECTORED_HANDLER: AtomicUsize = AtomicUsize::new(0);
/// 已記錄過的例外發生位置（指令位址），每個位置只記一次，0 是空位：
/// 會自行捕捉例外的程式碼會在同一位置反覆引發例外（某玩家的
/// OptiScaler，2026-11-07，逐 byte 探測記憶體：2.2.2 保留的 8 行裏佔
/// 7 行，數秒後真正令遊戲關閉的那一行反而沒寫下）。
static REPORTED_FAULT_SITES: [AtomicUsize; FAULT_SITE_CAPACITY] =
    [const { AtomicUsize::new(0) }; FAULT_SITE_CAPACITY];
const FAULT_SITE_CAPACITY: usize = 32;
/// 外掛程式安裝 [`unhandled_exception_entry`] 之前，Windows 原本會呼叫
/// 的未捕捉例外過濾器（0 表示原本沒有）。
static PRIOR_UNHANDLED_FILTER: AtomicUsize = AtomicUsize::new(0);
/// 外掛程式的未捕捉例外過濾器是否已安裝（1 是、0 否）。
static UNHANDLED_INSTALLED: AtomicU32 = AtomicU32::new(0);

/// 未捕捉例外過濾器的函數型別，與 Windows 的定義一致。
type UnhandledFilterFn = unsafe extern "system" fn(*const EXCEPTION_POINTERS) -> i32;

/// 把存起來的整數還原成檔案控制代碼。
fn handle_from_bits(bits: isize) -> HANDLE {
    HANDLE(bits as *mut core::ffi::c_void)
}

/// 把位元組即時寫入崩潰日誌檔。
///
/// # Safety
/// `file` 必須是保持開啟的日誌檔控制代碼，`bytes` 在呼叫期間有效。
unsafe fn emit_bytes(file: HANDLE, bytes: &[u8]) {
    // SAFETY: 由呼叫者保證控制代碼與緩衝區有效；寫入不取鎖、不配置記憶體。
    let _ = unsafe { WriteFile(file, Some(bytes), None, None) };
}

/// 把存起來的整數還原成未捕捉例外過濾器函數指標。
///
/// # Safety
/// `bits` 必須是先前由 Windows 回傳的過濾器函數指標轉成的整數。
unsafe fn filter_from_bits(bits: usize) -> UnhandledFilterFn {
    // SAFETY: 由呼叫者保證 `bits` 來自 Windows 回傳的過濾器指標。
    unsafe { std::mem::transmute::<usize, UnhandledFilterFn>(bits) }
}

/// 安裝崩潰即時記錄：例外發生當下直接寫入 `file`（日誌檔）。只註冊
/// 一次，至 [`shutdown`] 為止；重複呼叫只更新直寫的檔案。
fn install_crash_reporting(file: &File) {
    if let Ok(kept) = file.try_clone() {
        CRASH_HANDLE.store(kept.as_raw_handle() as isize, Ordering::Release);
        *lock_unpoisoned(&CRASH_HANDLE_OWNER) = Some(kept);
    }
    if VECTORED_HANDLER.load(Ordering::Acquire) != 0 {
        return;
    }
    // SAFETY: `vectored_exception_entry` 是外掛程式自己的函數，在
    // `remove_crash_reporting` 於卸載前將它移除之前一直有效。
    let handler = unsafe { AddVectoredExceptionHandler(1, Some(vectored_exception_entry)) };
    VECTORED_HANDLER.store(handler as usize, Ordering::Release);
    // SAFETY: `unhandled_exception_entry` 同理；它取代的過濾器會被保留、
    // 在它之後呼叫，並在移除時放回原處。
    let before = unsafe { SetUnhandledExceptionFilter(Some(unhandled_exception_entry)) };
    PRIOR_UNHANDLED_FILTER.store(before.map_or(0, |filter| filter as usize), Ordering::Release);
    UNHANDLED_INSTALLED.store(1, Ordering::Release);
}

/// 移除例外處理常式（外掛程式即將卸載，其程式碼將不存在）。
fn remove_crash_reporting() {
    let handler = VECTORED_HANDLER.swap(0, Ordering::AcqRel);
    if handler != 0 {
        // SAFETY: 這是 `AddVectoredExceptionHandler` 回傳的控制代碼，只移除一次。
        unsafe { RemoveVectoredExceptionHandler(handler as *const core::ffi::c_void) };
    }
    if UNHANDLED_INSTALLED.swap(0, Ordering::AcqRel) != 0 {
        let before = PRIOR_UNHANDLED_FILTER.swap(0, Ordering::AcqRel);
        // SAFETY: 把原本的過濾器原樣放回（原本沒有便是 0）；若期間有人
        // 在外掛程式之上再裝了別的過濾器，則維持現狀不動（它可能呼叫
        // 外掛程式的過濾器，無從得知）。
        unsafe {
            let before: LPTOP_LEVEL_EXCEPTION_FILTER =
                (before != 0).then(|| filter_from_bits(before));
            let current = SetUnhandledExceptionFilter(before);
            if current.is_some_and(|filter| filter as usize != unhandled_exception_entry as *const () as usize) {
                SetUnhandledExceptionFilter(current);
            }
        }
    }
}

/// 遊戲的每個例外在被任何人捕捉之前先經過這裏：會終止程序的那種
/// （`crash::FATAL`）即時寫入日誌，註明當時執行的是誰的程式碼（外掛
/// 程式、遊戲、還是其他外掛程式），每個發生位置只寫一次，上限
/// [`FAULT_SITE_CAPACITY`] 個。直寫檔案、不取鎖、不配置記憶體：遊戲
/// 當時可能正在崩潰。除此之外甚麼也不做，遊戲的原有處理照常進行
/// （它可能捕捉到該例外；沒人捕捉的那個由
/// [`unhandled_exception_entry`] 交代）。
///
/// # Safety
/// 由 Windows 以例外的指標呼叫。
unsafe extern "system" fn vectored_exception_entry(info: *mut EXCEPTION_POINTERS) -> i32 {
    /// Windows 的 `EXCEPTION_CONTINUE_SEARCH`：例外交回後續處理。
    const CONTINUE_SEARCHING: i32 = 0;
    // SAFETY: Windows 提供的例外指標，只讀取；控制代碼是保持開啟的日誌檔。
    unsafe {
        let Some(record) = info.as_ref().and_then(|info| info.ExceptionRecord.as_ref()) else {
            return CONTINUE_SEARCHING;
        };
        let handle = CRASH_HANDLE.load(Ordering::Acquire);
        if handle == 0
            || !crash::is_fatal(record.ExceptionCode.0 as u32)
            || !claim_fault_site(record.ExceptionAddress as usize)
        {
            return CONTINUE_SEARCHING;
        }
        let elapsed = seconds_since_start();
        let mut line = crash::Line::new();
        let _ = write!(line, "[{elapsed:>9.3}] an exception, caught or not (said once for its place): ");
        crash::describe(record, &mut line);
        let _ = line.write_str("\n");
        let file = handle_from_bits(handle);
        emit_bytes(file, line.as_bytes());
        emit_caller_chain(file, record.ExceptionAddress as usize);
        let _ = FlushFileBuffers(file);
    }
    CONTINUE_SEARCHING
}

/// 把導致 `fault` 處例外的呼叫鏈寫入日誌（`file`），方式與
/// [`vectored_exception_entry`] 相同：在堆疊上組裝、不取鎖
/// （`crash::callers`）。不 flush，由呼叫者其後一併處理。
fn emit_caller_chain(file: HANDLE, fault: usize) {
    let mut frames = [core::ptr::null_mut(); crash::CALLERS];
    let found = crash::callers(fault, &mut frames);
    let mut line = crash::Line::new();
    let _ = line.write_str("            called from: ");
    crash::write_callers(found, &mut line);
    let _ = line.write_str("\n");
    // SAFETY: 保持開啟的日誌檔控制代碼；一行文字在堆疊上。
    unsafe { emit_bytes(file, line.as_bytes()) };
}

/// `place`（例外的指令位址）是否首次出現：是的話佔下
/// [`REPORTED_FAULT_SITES`] 的一個空位（尚有空位時），並回報首次。
fn claim_fault_site(place: usize) -> bool {
    for slot in &REPORTED_FAULT_SITES {
        match slot.compare_exchange(0, place, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(taken) if taken == place => return false,
            Err(_) => {}
        }
    }
    false
}

/// 沒人捕捉到的例外，即真正令遊戲結束的那個（Windows 在自家崩潰處理
/// 之前的最後機會）：以與 [`vectored_exception_entry`] 相同的方式寫入
/// 日誌，然後交給外掛程式安裝之前原本的過濾器。
///
/// # Safety
/// 由 Windows 以例外的指標呼叫。
unsafe extern "system" fn unhandled_exception_entry(info: *const EXCEPTION_POINTERS) -> i32 {
    /// Windows 的 `EXCEPTION_CONTINUE_SEARCH`：交回 Windows 自行處理。
    const CONTINUE_SEARCHING: i32 = 0;
    // SAFETY: Windows 提供的例外指標，只讀取；控制代碼是保持開啟的
    // 日誌檔；原本的過濾器以 Windows 給這裏的同一份資料呼叫。
    unsafe {
        let handle = CRASH_HANDLE.load(Ordering::Acquire);
        if handle != 0
            && let Some(record) = info.as_ref().and_then(|info| info.ExceptionRecord.as_ref())
        {
            let elapsed = seconds_since_start();
            let mut line = crash::Line::new();
            let _ = write!(line, "[{elapsed:>9.3}] the game is crashing, nothing caught it: ");
            crash::describe(record, &mut line);
            let _ = line.write_str("\n");
            let file = handle_from_bits(handle);
            emit_bytes(file, line.as_bytes());
            let _ = FlushFileBuffers(file);
        }
        // 導致崩潰的呼叫鏈已在首次見到該例外時寫下
        // （[`vectored_exception_entry`]）：從這裏走堆疊已到不了那裏。
        match PRIOR_UNHANDLED_FILTER.load(Ordering::Acquire) {
            0 => CONTINUE_SEARCHING,
            before => {
                let before = filter_from_bits(before);
                before(info)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 日誌目錄
// ---------------------------------------------------------------------------

/// 日誌目錄（`Documents\YestPlay\logs`），首次呼叫時解析並快取。
pub fn log_dir() -> &'static PathBuf {
    CACHED_LOG_DIR.get_or_init(|| documents_dir().join("YestPlay").join("logs"))
}

/// 玩家的「文件」資料夾（以 Windows 的記錄為準，不論它被搬到哪裏）。
pub fn documents_dir() -> PathBuf {
    // SAFETY: Windows 交回一個 CoTaskMem 字串，在這裏讀完才釋放。
    unsafe {
        match SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None) {
            Ok(pwstr) => {
                let path = pwstr.to_string().map(PathBuf::from);
                CoTaskMemFree(Some(pwstr.0 as *const _));
                path.unwrap_or_else(|_| documents_fallback())
            }
            Err(_) => documents_fallback(),
        }
    }
}

/// 向 Windows 查詢失敗時的退路：`USERPROFILE` 下的 `Documents`，
/// 連這個也沒有便用暫存目錄。
fn documents_fallback() -> PathBuf {
    std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Documents")).unwrap_or_else(std::env::temp_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本測試的完整名稱，供以獨立程序重跑它來製造崩潰時指定。
    const CRASH_TEST: &str = "log::tests::writes_a_crash_into_the_log_as_it_happens_and_lets_it_go_on";

    /// 在獨立程序（以 `YESTPLAY_CRASH_LOG` 告知而重跑的本測試）裏做一次
    /// 壞記憶體存取：日誌寫明那是甚麼、在哪裏發生，程序仍如常結束。
    /// 移除之後，處理常式確實不在。
    #[test]
    fn writes_a_crash_into_the_log_as_it_happens_and_lets_it_go_on() {
        if let Ok(path) = std::env::var("YESTPLAY_CRASH_LOG") {
            let file = File::create(path).unwrap();
            install_crash_reporting(&file);
            // SAFETY: 沒有安全可言：故意寫入一個甚麼也沒有的位址。
            unsafe { std::ptr::without_provenance_mut::<u8>(0x10).write_volatile(1) };
            unreachable!("the bad access didn't end the process");
        }
        let dir = std::env::temp_dir().join(format!("yestplay-plugin-crash-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plugin.log");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CRASH_TEST, "--nocapture", "--test-threads=1"])
            .env("YESTPLAY_CRASH_LOG", &path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success(), "the crash was caught: the game would have gone on wrongly");
        let text = fs::read_to_string(&path).unwrap();
        // 例外引發時先記一次，其後沒人捕捉、成為終止程序的那個再記一次：
        // 兩次都在同一位置。
        assert!(
            text.contains("] an exception, caught or not (said once for its place): access violation (0xC0000005) at "),
            "{text}"
        );
        assert!(
            text.contains("] the game is crashing, nothing caught it: access violation (0xC0000005) at "),
            "{text}"
        );
        // 連同導致崩潰的呼叫鏈，由出事函數的呼叫者一路到執行緒起點：
        // 先是本測試執行檔裏的測試框架，然後是 Windows 的。
        let called = text.lines().find(|line| line.starts_with("            called from: ")).unwrap_or_default();
        assert!(called.contains(".exe+0x") && called.contains(" <- ") && called.contains("ntdll.dll+0x"), "{text}");
        assert_eq!(text.matches("            called from: ").count(), 1, "{text}");
        assert_eq!(text.matches(", writing 0x0000000000000010").count(), 2, "{text}");
        let _ = fs::remove_dir_all(&dir);
        // 在本程序內：只註冊一次，shutdown 時移除。
        let file = File::create(std::env::temp_dir().join(format!("yestplay-plugin-crash-{}.log", std::process::id())))
            .unwrap();
        install_crash_reporting(&file);
        let first = VECTORED_HANDLER.load(Ordering::Acquire);
        install_crash_reporting(&file);
        assert!(first != 0 && VECTORED_HANDLER.load(Ordering::Acquire) == first, "registered once");
        remove_crash_reporting();
        assert_eq!(VECTORED_HANDLER.load(Ordering::Acquire), 0);
        assert_eq!(UNHANDLED_INSTALLED.load(Ordering::Acquire), 0);
    }

    /// 在同一位置反覆引發的例外（自行捕捉的程式碼）只寫一次，其後的
    /// 其他位置仍各有自己的一行。
    #[test]
    fn says_each_place_once() {
        assert!(claim_fault_site(0x7000_0001));
        assert!(!claim_fault_site(0x7000_0001));
        assert!(!claim_fault_site(0x7000_0001));
        assert!(claim_fault_site(0x7000_0002));
    }

    #[test]
    fn writes_off_the_callers_thread_in_order_and_finishes_before_handing_the_file_back() {
        let dir = std::env::temp_dir().join(format!("yestplay-log-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = File::create(dir.join("plugin.log")).unwrap();
        let writer = spawn_writer(dir.clone(), file).unwrap();
        for i in 0..1000 {
            writer.sender.send(WorkItem::Line(format!("line {i}"))).unwrap();
        }
        // 檔案內容在寫入執行緒上產生，不在呼叫者（遊戲裏即遊戲執行緒）上。
        let caller = std::thread::current().id();
        let (made_on, made) = mpsc::channel();
        writer
            .sender
            .send(WorkItem::File((
                "textures.txt",
                Box::new(move || {
                    made_on.send(std::thread::current().id()).unwrap();
                    "kinds".to_string()
                }),
            )))
            .unwrap();
        // 停止時等已排隊的工作全部做完。
        let WriterThread { sender, handle } = writer;
        drop(sender);
        drop(handle.join().unwrap());
        assert_ne!(made.recv().unwrap(), caller);
        let lines: Vec<String> =
            fs::read_to_string(dir.join("plugin.log")).unwrap().lines().map(String::from).collect();
        assert_eq!(lines.len(), 1000);
        assert!(lines.iter().enumerate().all(|(i, line)| *line == format!("line {i}")));
        assert_eq!(fs::read_to_string(dir.join("textures.txt")).unwrap(), "kinds");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 時間戳的闊度與小數位數固定，秒數變大時只是左邊空格減少。
    #[test]
    fn stamps_lines_with_a_fixed_width_clock() {
        assert_eq!(stamped_message(0.0, "ready"), "[    0.000] ready");
        assert_eq!(stamped_message(1.5, "ready"), "[    1.500] ready");
        assert_eq!(stamped_message(123.4567, "ready"), "[  123.457] ready");
        assert_eq!(stamped_message(0.0, ""), "[    0.000] ");
    }

    /// 直接執行工作時，行寫入日誌檔、延後檔案寫入指定目錄，互不干擾。
    #[test]
    fn executes_a_line_and_a_file_side_by_side() {
        let dir = std::env::temp_dir().join(format!("yestplay-log-execute-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut file = File::create(dir.join("plugin.log")).unwrap();
        execute_work(&mut file, &dir, WorkItem::Line("first".to_string()));
        execute_work(
            &mut file,
            &dir,
            WorkItem::File(("notes.txt", Box::new(|| "contents".to_string()))),
        );
        execute_work(&mut file, &dir, WorkItem::Line("second".to_string()));
        drop(file);
        assert_eq!(fs::read_to_string(dir.join("plugin.log")).unwrap(), "first\nsecond\n");
        assert_eq!(fs::read_to_string(dir.join("notes.txt")).unwrap(), "contents");
        let _ = fs::remove_dir_all(&dir);
    }
}
