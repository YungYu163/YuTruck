//! Windows 原生選取對話框：選資料夾（找不到遊戲時由玩家親自指出位置、或圖示包
//! 資料夾），以及選檔案（桌布、圖示包的 .zip）。一律用系統自己的對話框，
//! 不自製介面。

use std::path::PathBuf;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    IShellItem, SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, PCWSTR};

/// 對話框要選的是甚麼：資料夾，或檔案（附種類名稱與副檔名樣式）。
enum Wanted<'a> {
    Folder,
    Files { kinds: &'a str, pattern: &'a str },
}

/// 把副檔名清單拼成對話框的篩選樣式：`["png", "jpg"]` 變成 `*.png;*.jpg`，
/// 空清單則是空字串。
fn extension_pattern(extensions: &[&str]) -> String {
    let mut pattern = String::new();
    for (position, extension) in extensions.iter().enumerate() {
        if position > 0 {
            pattern.push(';');
        }
        pattern.push_str("*.");
        pattern.push_str(extension);
    }
    pattern
}

/// 請玩家選一個資料夾，對話框疊在 `owner` 視窗之上（其控制代碼；0 代表無主視窗），
/// 標題為 `title`。回傳選中的資料夾；玩家取消時為 `None`。此函數會阻塞至選完為止，
/// 對話框本身在專屬執行緒上運行（COM 須在該執行緒按其要求初始化）。
pub fn folder(owner: isize, title: &str) -> Option<PathBuf> {
    let heading = title.to_owned();
    let chosen = run_on_dialog_thread(move || {
        // SAFETY: 已在初始化好 COM 的執行緒上（`run_on_dialog_thread`）；主視窗由呼叫方提供，或不存在。
        unsafe { present_picker(HWND(owner as *mut _), &heading, Wanted::Folder, false) }
    });
    chosen.into_iter().next()
}

/// 請玩家選檔案，對話框疊在 `owner` 視窗之上，標題為 `title`：只列出副檔名屬於
/// `extensions`（例如 `["png", "jpg"]`，在對話框中以 `kinds` 名稱呈現）的檔案，
/// `several` 為真時可多選。玩家取消時回傳空清單。
pub fn files(owner: isize, title: &str, kinds: &str, extensions: &[&str], several: bool) -> Vec<PathBuf> {
    let heading = title.to_owned();
    let label = kinds.to_owned();
    let pattern = extension_pattern(extensions);
    run_on_dialog_thread(move || {
        // SAFETY: 已在初始化好 COM 的執行緒上（`run_on_dialog_thread`）；主視窗由呼叫方提供，或不存在。
        unsafe {
            present_picker(
                HWND(owner as *mut _),
                &heading,
                Wanted::Files { kinds: &label, pattern: &pattern },
                several,
            )
        }
    })
}

/// 在專屬執行緒上運行對話框：COM 按對話框的要求在該執行緒初始化與收尾，
/// 呼叫方在此等待結果；執行緒異常結束時回傳空清單。
fn run_on_dialog_thread(dialog: impl FnOnce() -> Vec<PathBuf> + Send + 'static) -> Vec<PathBuf> {
    let worker = std::thread::spawn(move || {
        // SAFETY: 這是新執行緒，COM 由它自己初始化、也由它自己收尾。
        let com_ready = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let chosen = dialog();
        if com_ready {
            // SAFETY: 撤銷本執行緒自己的 CoInitializeEx，且已在最後一次 COM 呼叫之後。
            unsafe { CoUninitialize() };
        }
        chosen
    });
    worker.join().unwrap_or_default()
}

/// 顯示 Windows 選取對話框：選資料夾，或選檔案（`wanted` 帶種類名稱與樣式）。
///
/// # Safety
///
/// 呼叫執行緒必須已按單執行緒公寓模式初始化 COM（見 `run_on_dialog_thread`）。
unsafe fn present_picker(owner: HWND, title: &str, wanted: Wanted<'_>, several: bool) -> Vec<PathBuf> {
    // SAFETY: 對話框是此處建立的 COM 物件，所在執行緒已初始化 COM（呼叫方的承諾）；
    // 篩選條件的字串在讀取它們的呼叫完成前保持存活；每項結果都在釋放前讀取完畢。
    unsafe {
        let dialog = match CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) {
            Ok(dialog) => dialog,
            Err(_) => return Vec::new(),
        };
        let base_options = match dialog.GetOptions() {
            Ok(options) => options,
            Err(_) => return Vec::new(),
        };
        let options = match (&wanted, several) {
            (Wanted::Folder, _) => base_options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM,
            (Wanted::Files { .. }, true) => {
                base_options | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM | FOS_ALLOWMULTISELECT
            }
            (Wanted::Files { .. }, false) => base_options | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM,
        };
        let _ = dialog.SetOptions(options);
        let _ = dialog.SetTitle(&HSTRING::from(title));
        if let Wanted::Files { kinds, pattern } = wanted {
            let kinds_text = HSTRING::from(kinds);
            let pattern_text = HSTRING::from(pattern);
            let filter = [COMDLG_FILTERSPEC {
                pszName: PCWSTR(kinds_text.as_ptr()),
                pszSpec: PCWSTR(pattern_text.as_ptr()),
            }];
            let _ = dialog.SetFileTypes(&filter);
        }
        // 玩家取消時 Show 回傳錯誤，視作沒有選任何東西。
        let owner_window = if owner.0.is_null() { None } else { Some(owner) };
        if dialog.Show(owner_window).is_err() {
            return Vec::new();
        }
        let results = match dialog.GetResults() {
            Ok(results) => results,
            Err(_) => return Vec::new(),
        };
        let total = results.GetCount().unwrap_or(0);
        let mut paths = Vec::new();
        for position in 0..total {
            if let Ok(item) = results.GetItemAt(position) {
                if let Some(path) = item_path(&item) {
                    paths.push(path);
                }
            }
        }
        paths
    }
}

/// 選取項目在磁碟上的路徑；取不到檔案系統路徑時為 `None`。
///
/// # Safety
///
/// 呼叫執行緒必須已初始化 COM。
unsafe fn item_path(item: &IShellItem) -> Option<PathBuf> {
    // SAFETY: 項目以借用方式傳入、仍然存活；其名稱是 CoTaskMem 字串，先讀取再釋放。
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as *const _));
        path
    }
}

#[cfg(test)]
mod tests {
    use super::extension_pattern;

    // 篩選樣式的拼法：逐項加 `*.`，以分號分隔；空清單是空字串。
    #[test]
    fn builds_the_extension_pattern() {
        assert_eq!(extension_pattern(&["png", "jpg"]), "*.png;*.jpg");
        assert_eq!(extension_pattern(&["zip"]), "*.zip");
        assert_eq!(extension_pattern(&[]), "");
    }
}
