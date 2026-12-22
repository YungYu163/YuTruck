//! 建置腳本：先保證打包所需的介面輸出目錄存在，再交給 Tauri 產生其建置資料。

use std::path::PathBuf;

/// 介面建置產物所在位置（相對本 crate 的上層目錄）。
fn ui_dist_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ui/dist")
}

/// 全新檢出時介面尚未建置、目錄不存在；先建空目錄佔位，令檢查與測試不致在此失敗。
/// 正式打包前介面建置會把真正的產物放進同一目錄。
fn ensure_ui_dist_placeholder() {
    let dist = ui_dist_dir();
    if !dist.exists() {
        std::fs::create_dir_all(&dist).expect("creating ui/dist");
    }
}

fn main() {
    ensure_ui_dist_placeholder();
    tauri_build::build()
}
