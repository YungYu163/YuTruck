//! 測試用的暫存資料夾，釋放時自動刪除。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

/// 一個已建立的暫存資料夾；離開作用域時連同內容一併移除。
pub struct TempDir {
    pub path: PathBuf,
}

impl TempDir {
    /// 在系統暫存位置建立一個全新資料夾：名稱帶程序編號與流水號，
    /// 同一程序內多次建立互不相撞。建立失敗直接 panic，令測試即時失敗。
    pub fn new() -> Self {
        static 流水號: AtomicU32 = AtomicU32::new(0);
        let 編號 = 流水號.fetch_add(1, Ordering::Relaxed);
        let 資料夾 = std::env::temp_dir().join(format!("westplay-mapdata-{}-{編號}", std::process::id()));
        std::fs::create_dir_all(&資料夾).unwrap();
        Self { path: 資料夾 }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // 刪除失敗不影響測試結果，靜默略過。
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
