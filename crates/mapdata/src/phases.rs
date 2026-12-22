//! 建圖耗時量測（診斷用，預設完全靜默）。
//!
//! 設定環境變數 `YESTPLAY_MAP_PHASES` 後，每個建圖步驟開始時會把
//! 「距第一步的秒數＋步驟名」寫到標準錯誤，並附上自上次輸出以來
//! 長大了的各項最大值（供以真實資料界定工作量）。未設定時不寫任何東西、
//! 也不做記錄，正式玩家不受影響。環境變數名沿用舊名，避免量測習慣失效。

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// 量測是否開啟，只在第一次查詢時讀環境變數，之後固定。
fn measuring() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("YESTPLAY_MAP_PHASES").is_some())
}

/// 各項量測目前見過的最大值，以及它自上次輸出後是否又長大。
fn maxima() -> &'static Mutex<BTreeMap<&'static str, (u64, bool)>> {
    static MAXIMA: OnceLock<Mutex<BTreeMap<&'static str, (u64, bool)>>> = OnceLock::new();
    MAXIMA.get_or_init(Mutex::default)
}

/// 標記步驟 `name` 開始（量測開啟時）：先印出長大了的最大值，再印步驟與秒數。
pub fn mark(name: &str) {
    static FIRST: OnceLock<Instant> = OnceLock::new();
    if !measuring() {
        return;
    }
    // 鎖中毒（其他執行緒在持鎖時 panic）不該令量測本身再 panic：取回內部資料繼續。
    let mut maxima = maxima().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    for (what, (value, grew)) in maxima.iter_mut() {
        if *grew {
            eprintln!("largest {what}: {value}");
            *grew = false;
        }
    }
    let seconds = FIRST.get_or_init(Instant::now).elapsed().as_secs_f64();
    eprintln!("phase {seconds:8.2} s  {name}");
}

/// 記下 `value`（若是 `what` 至今最大）：在下一次 [`mark`] 時印出。量測未開時什麼都不做。
pub fn most(what: &'static str, value: u64) {
    if !measuring() {
        return;
    }
    let mut maxima = maxima().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match maxima.get_mut(what) {
        Some(kept) => {
            if value > kept.0 {
                *kept = (value, true);
            }
        }
        None => {
            maxima.insert(what, (value, true));
        }
    }
}
