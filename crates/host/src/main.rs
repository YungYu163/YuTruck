//! 開發用獨立主機：`yestplay-host [url] [--size WxH]`。
//! 未給網址時，顯示內建測試頁。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use yestplay_host::settings::SharedSettings;
use yestplay_host::{Config, Content, SCREEN_HEIGHT, SCREEN_WIDTH, TEST_PAGE, run};

/// 命令列整理後的結果：畫面尺寸，以及可選的起始網址。
struct 啟動參數 {
    寬度: u32,
    高度: u32,
    網址: Option<String>,
}

/// 逐一讀取參數；`--size WxH` 只覆寫能成功解析的那一邊，
/// 其餘參數視為網址，後出現者覆蓋先前者（與原行為相同）。
fn 解析參數() -> 啟動參數 {
    let mut 參數 = 啟動參數 { 寬度: SCREEN_WIDTH, 高度: SCREEN_HEIGHT, 網址: None };
    let mut 待讀 = std::env::args().skip(1);
    while let Some(項目) = 待讀.next() {
        if 項目 == "--size" {
            if let Some((寬文字, 高文字)) = 待讀.next().as_deref().and_then(|文字| 文字.split_once('x')) {
                參數.寬度 = 寬文字.parse().unwrap_or(參數.寬度);
                參數.高度 = 高文字.parse().unwrap_or(參數.高度);
            }
        } else {
            參數.網址 = Some(項目);
        }
    }
    參數
}

/// 資料目錄：優先放在 LOCALAPPDATA 之下，取不到時退回系統暫存目錄。
fn 資料目錄() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(|目錄| PathBuf::from(目錄).join("YestPlay"))
        .unwrap_or_else(|| std::env::temp_dir().join("YestPlay"))
}

/// 把主機回報的狀態印成一行，方便開發時在主控台觀察。
fn 印出狀態(狀態: &yestplay_host::Status) {
    println!(
        "frames/s {:>3} (dropped total {}), game {}, screen {}{}",
        狀態.frames_per_second,
        狀態.dropped_total,
        if 狀態.game_connected { "connected" } else { "not running" },
        if 狀態.screen_drawing { "drawing" } else { "not visible" },
        狀態.error.as_deref().map(|錯誤| format!(" — {錯誤}")).unwrap_or_default(),
    )
}

/// 以啟動參數組裝設定；獨立主機不保存設定、也不建地圖，
/// 這兩件事都留給正式程式處理。
fn 組裝設定(參數: 啟動參數) -> Config {
    let 目錄 = 資料目錄();
    Config {
        width: 參數.寬度,
        height: 參數.高度,
        content: 參數
            .網址
            .map(Content::Url)
            .unwrap_or_else(|| Content::Html(TEST_PAGE.to_string())),
        data_dir: 目錄,
        open_request: Arc::default(),
        accounts: Arc::default(),
        settings: Arc::new(SharedSettings::default()),
        on_settings: Box::new(|_| {}),
        customize_changed: Arc::default(),
        game: Arc::default(),
        map_builder: None,
        on_status: Box::new(印出狀態),
    }
}

fn main() {
    let 參數 = 解析參數();
    let (寬度, 高度) = (參數.寬度, 參數.高度);
    let 設定 = 組裝設定(參數);
    // 同一時間只容許一個 YestPlay（正式程式或這個獨立主機）。
    let Some(_實例) = yestplay_host::Instance::claim() else {
        eprintln!("YestPlay is already running; quit it first.");
        std::process::exit(1);
    };
    println!("YestPlay host {寬度}x{高度}; Ctrl+C to quit");
    if let Err(錯誤) = run(設定, Arc::new(AtomicBool::new(false))) {
        eprintln!("host failed: {錯誤}");
        std::process::exit(1);
    }
}
