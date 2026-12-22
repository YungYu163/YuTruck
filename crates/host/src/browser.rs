//! 在玩家自己的瀏覽器開啟網頁，離開 WestPlay 之外呈現。

use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

/// ShellExecute 的慣例：回傳值大於 32 才算成功，其餘皆為錯誤碼。
const 成功門檻: usize = 32;

/// 以玩家預設瀏覽器開啟 `url`。只用於 WestPlay 自己指定的固定地址
/// （程式各指令各自開啟的固定頁面），絕不開啟頁面要求開啟的地址。
pub fn open(url: &str) {
    let 地址 = HSTRING::from(url);
    // 安全前提：操作名稱與地址皆為以空字元結尾的寬字串，且存活至呼叫結束；
    // 參數與資料夾傳空指標（表示無），亦無擁有者視窗。
    let 結果 = unsafe { ShellExecuteW(None, w!("open"), &地址, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    let 錯誤碼 = 結果.0 as usize;
    if 錯誤碼 <= 成功門檻 {
        log!("[browser] {url} didn't open (ShellExecute {錯誤碼})");
    }
}
