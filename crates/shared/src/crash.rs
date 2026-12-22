//! 把原生崩潰寫成人話，進日誌：是甚麼崩潰、死在誰的程式碼裏。不是 Rust panic
//! 的崩潰（壞記憶體存取、堆疊溢位、別的 DLL 裏出事）會令主程式或遊戲即時結束，
//! 一行都不留；玩家回報只說「它關了」（2026-11-06：按安裝時 companion 關閉、
//! 遊戲一開就關）。主程式與插件的處理器（`yestplay_host::log`、`yestplay::log`）
//! 把 [`describe`] 組好的一行直接寫進各自的日誌檔。
//!
//! 這段程式在程序垂死時執行，所以不取鎖、不分配記憶體：一行字在堆疊上組好
//! （[`Line`]），由呼叫方一次 `WriteFile` 寫出。

use core::fmt::{self, Write};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_RECORD, RtlCaptureStackBackTrace};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
    GetModuleHandleExW,
};
use windows::core::PCWSTR;

/// 值得留一行的崩潰代碼：無人接住便令程序結束的那些。C++ 例外（0xE06D7363）
/// 不在此列，遊戲運行時本來就常拋常接。
pub const FATAL: [u32; 8] = [
    0xC000_0005, // 存取違規
    0xC000_001D, // 非法指令
    0xC000_0096, // 特權指令
    0xC000_00FD, // 堆疊溢位
    0xC000_0094, // 整數除以零
    0xC000_0095, // 整數溢位
    0xC000_0374, // 堆積損壞
    0xC000_0006, // 分頁錯誤（映射進記憶體的檔案讀不到）
];

/// 代碼與人話名稱的對照；比 [`FATAL`] 多一項 fail-fast，它有名字但不算致命清單。
const NAMES: [(u32, &str); 9] = [
    (0xC000_0005, "access violation"),
    (0xC000_001D, "illegal instruction"),
    (0xC000_0096, "privileged instruction"),
    (0xC000_00FD, "stack overflow"),
    (0xC000_0094, "integer divide by zero"),
    (0xC000_0095, "integer overflow"),
    (0xC000_0374, "heap corruption"),
    (0xC000_0006, "in-page error"),
    (0xC000_0409, "fail-fast (an abort)"),
];

/// `code` 是否屬於 [`FATAL`] 的致命崩潰。
pub fn is_fatal(code: u32) -> bool {
    FATAL.contains(&code)
}

/// 崩潰代碼的人話名稱；不認識的一律叫例外。
pub fn name(code: u32) -> &'static str {
    NAMES
        .iter()
        .find_map(|&(known, label)| (known == code).then_some(label))
        .unwrap_or("exception")
}

/// 一行的容量（位元組），足夠放路徑加一串呼叫鏈。
const LINE_CAPACITY: usize = 768;

/// 在堆疊上組的一行字：放不下的部分截掉，不分配記憶體。
pub struct Line {
    storage: [u8; LINE_CAPACITY],
    used: usize,
}

impl Line {
    pub fn new() -> Self {
        Self { storage: [0; LINE_CAPACITY], used: 0 }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.storage[..self.used]
    }

    /// `text` 開頭能塞進剩餘空間的最長前綴長度，截斷點退到字元邊界。
    fn fitting_prefix(&self, text: &str) -> usize {
        let room = self.storage.len() - self.used;
        let mut take = text.len().min(room);
        while !text.is_char_boundary(take) {
            take -= 1;
        }
        take
    }
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let take = self.fitting_prefix(text);
        self.storage[self.used..self.used + take].copy_from_slice(&text.as_bytes()[..take]);
        self.used += take;
        Ok(())
    }
}

/// 把 `record` 寫上 `line`：名稱與代碼、位址所在的模組與模組內偏移；壞記憶體
/// 存取再補上做了甚麼、碰了哪個位址（例：`access violation (0xC0000005) at
/// C:\…\yestplay.dll+0x1a2b3, reading 0x0000000000000010`）。
pub fn describe(record: &EXCEPTION_RECORD, line: &mut Line) {
    let code = record.ExceptionCode.0 as u32;
    let _ = write!(line, "{} ({code:#010X}) at ", name(code));
    emit_module_place(record.ExceptionAddress as usize, line);
    if let Some(detail) = access_detail(record, code) {
        let _ = write!(line, ", {} {:#018x}", detail.0, detail.1);
    }
}

/// 存取違規的補充：動作名稱與被碰的位址；不是存取違規、或參數不足時無。
fn access_detail(record: &EXCEPTION_RECORD, code: u32) -> Option<(&'static str, usize)> {
    if code != 0xC000_0005 || record.NumberParameters < 2 {
        return None;
    }
    let action = match record.ExceptionInformation[0] {
        0 => "reading",
        1 => "writing",
        8 => "running code at",
        _ => "touching",
    };
    Some((action, record.ExceptionInformation[1]))
}

/// [`callers`] 最多讀多少層呼叫（處理器自己的也算在內）。
pub const CALLERS: usize = 62;

/// 例外在 `fault` 拋出時，該執行緒正身處的呼叫鏈（回傳位址，最內層先），由在
/// 同一執行緒處理例外的處理器讀取（插件的 vectored handler、未處理例外篩選器）：
/// 用 Windows 自己的堆疊回溯，不分配記憶體，由處理器經例外分派走到出事的呼叫。
/// 處理器自己那幾層（到 fault 為止）剔除；fault 不在鏈中則全留。只知崩潰地點
/// 說不清是誰呼叫的（玩家遊戲 2026-11-07 載入生涯時死在 ntdll：遊戲叫的，
/// 還是插件叫的？）。
pub fn callers(fault: usize, frames: &mut [*mut core::ffi::c_void; CALLERS]) -> &[*mut core::ffi::c_void] {
    // SAFETY: 陣列長度如型別所宣告，回溯只寫入這麼多格。
    let captured = (unsafe { RtlCaptureStackBackTrace(0, frames, None) }) as usize;
    let all = &frames[..captured.min(CALLERS)];
    // fault 之後才是出事前的呼叫；找不到便整條交回。
    match all.iter().position(|frame| *frame as usize == fault) {
        Some(at) => &all[at + 1..],
        None => all,
    }
}

/// 把 `frames` 寫上 `line`，以 ` <- ` 相連，每層寫模組檔名加模組內偏移。
pub fn write_callers(frames: &[*mut core::ffi::c_void], line: &mut Line) {
    for (index, frame) in frames.iter().enumerate() {
        if index > 0 {
            let _ = line.write_str(" <- ");
        }
        emit_place(*frame as usize, line, PlaceStyle::FileNameOnly);
    }
}

/// 位址的寫法：模組全路徑，或只寫檔名。
#[derive(Clone, Copy)]
enum PlaceStyle {
    FullPath,
    FileNameOnly,
}

/// 以全路徑寫 `address` 的出處：`模組+0x偏移`，不在任何模組則寫裸位址。
fn emit_module_place(address: usize, line: &mut Line) {
    emit_place(address, line, PlaceStyle::FullPath);
}

/// 查 `address` 所在的模組，把「模組+偏移」寫上 `line`。
fn emit_place(address: usize, line: &mut Line, style: PlaceStyle) {
    let mut module = HMODULE::default();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    // SAFETY: `address` 只作查詢、從不跟隨解引用；`module` 與路徑緩衝都是本地變數。
    unsafe {
        if GetModuleHandleExW(flags, PCWSTR(address as *const u16), &mut module).is_err() {
            let _ = write!(line, "{address:#x} (in no module)");
            return;
        }
        let mut path = [0u16; 260];
        let length = GetModuleFileNameW(Some(module), &mut path) as usize;
        let start = match style {
            PlaceStyle::FullPath => 0,
            PlaceStyle::FileNameOnly => file_name_start(&path[..length]),
        };
        for character in char::decode_utf16(path[start..length].iter().copied()) {
            let _ = line.write_char(character.unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        let _ = write!(line, "+{:#x}", address.wrapping_sub(module.0 as usize));
    }
}

/// UTF-16 路徑中檔名的起點：最後一個路徑分隔符之後，無分隔符則由頭開始。
fn file_name_start(path: &[u16]) -> usize {
    path.iter()
        .rposition(|&unit| unit == u16::from(b'\\') || unit == u16::from(b'/'))
        .map_or(0, |at| at + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::NTSTATUS;

    #[test]
    fn says_what_a_bad_read_was_and_whose_code_it_was_in() {
        let mut record = EXCEPTION_RECORD {
            ExceptionCode: NTSTATUS(0xC000_0005_u32 as i32),
            ExceptionAddress: describe as *mut core::ffi::c_void,
            NumberParameters: 2,
            ..Default::default()
        };
        record.ExceptionInformation[0] = 0;
        record.ExceptionInformation[1] = 0x10;
        let mut line = Line::new();
        describe(&record, &mut line);
        let said = core::str::from_utf8(line.as_bytes()).unwrap();
        assert!(said.starts_with("access violation (0xC0000005) at "), "{said}");
        // 本測試自己的執行檔，以及在其中的偏移。
        assert!(said.contains(".exe+0x"), "{said}");
        assert!(said.ends_with(", reading 0x0000000000000010"), "{said}");
    }

    /// 通往某地點的呼叫鏈：本測試的呼叫在其中，以執行檔檔名呈現。
    #[test]
    #[inline(never)]
    fn tells_the_calls_that_led_somewhere() {
        let mut frames = [core::ptr::null_mut(); CALLERS];
        // 不在鏈中的地點：整條保留。
        let found = callers(0x10, &mut frames);
        assert!(found.len() > 2, "{}", found.len());
        let mut line = Line::new();
        write_callers(found, &mut line);
        let said = core::str::from_utf8(line.as_bytes()).unwrap();
        assert!(said.contains(" <- ") && said.contains(".exe+0x"), "{said}");
        assert!(!said.contains('\\'), "file names alone: {said}");
        // 以第一層作 fault：只剩它之後的。
        let mut again = [core::ptr::null_mut(); CALLERS];
        let first = callers(0x10, &mut again)[0] as usize;
        let mut after = [core::ptr::null_mut(); CALLERS];
        let later = callers(first, &mut after);
        assert!(later.len() < found.len());
    }

    #[test]
    fn an_address_in_no_module_is_said_as_it_is() {
        let mut line = Line::new();
        emit_module_place(0x10, &mut line);
        assert_eq!(core::str::from_utf8(line.as_bytes()).unwrap(), "0x10 (in no module)");
    }

    #[test]
    fn a_long_line_is_cut_on_a_characters_edge() {
        let mut line = Line::new();
        for _ in 0..400 {
            let _ = line.write_str("ğ");
        }
        assert_eq!(line.as_bytes().len(), 768);
        assert!(core::str::from_utf8(line.as_bytes()).is_ok());
    }

    #[test]
    fn only_crashes_that_end_a_process_are_fatal() {
        assert!(is_fatal(0xC000_0005) && is_fatal(0xC000_00FD));
        assert!(!is_fatal(0xE06D_7363), "a C++ exception, thrown and caught as games run");
        assert!(!is_fatal(0x8000_0003), "a breakpoint");
    }

    /// 每個致命代碼都有名字，fail-fast 有名字但不在致命清單，不認識的叫例外。
    #[test]
    fn every_fatal_code_has_a_name_and_unknowns_are_exceptions() {
        for code in FATAL {
            assert_ne!(name(code), "exception", "{code:#x}");
        }
        assert_eq!(name(0xC000_0409), "fail-fast (an abort)");
        assert!(!is_fatal(0xC000_0409));
        assert_eq!(name(0x1234_5678), "exception");
    }

    /// 存取違規以外的代碼、或參數不足，都不補動作細節。
    #[test]
    fn access_detail_needs_a_violation_with_two_parameters() {
        let mut record = EXCEPTION_RECORD { NumberParameters: 1, ..Default::default() };
        record.ExceptionInformation[0] = 1;
        record.ExceptionInformation[1] = 0x20;
        assert_eq!(access_detail(&record, 0xC000_0005), None);
        record.NumberParameters = 2;
        assert_eq!(access_detail(&record, 0xC000_0005), Some(("writing", 0x20)));
        assert_eq!(access_detail(&record, 0xC000_00FD), None);
    }
}
