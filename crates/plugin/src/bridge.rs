//! 插件這一端對共享橋的映射（共享格式見 `westplay-shared`）。
//!
//! 本檔只負責三件事：把共享記憶體映射起來並核對版本、憑心跳判斷主程式是否還在、
//! 以及彙總「車機畫面應否亮起」的條件。映射只建立一次，之後全程共用同一份。

use std::sync::atomic::Ordering;
use std::sync::{Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

use westplay_shared::{Bridge, BridgeMapping};

use crate::log;

/// 共享記憶體的映射，第一次用到時才建立；建立失敗也記下來，不再重試。
static SHARED_MAPPING: OnceLock<Option<BridgeMapping>> = OnceLock::new();

/// 版本不符的警告只寫一次，避免每一幀都刷日誌。
static VERSION_MISMATCH_TOLD: Once = Once::new();

/// 取得共享橋。共享記憶體建不起來時回傳 `None`；主程式版本與插件不一致時
/// （[`BridgeMapping::matches`]）同樣回傳 `None`，而且完全不讀寫橋上的任何欄位。
pub fn get() -> Option<&'static Bridge> {
    let mapping = shared_mapping()?;
    if mapping.matches() {
        return Some(mapping.bridge());
    }
    warn_version_mismatch_once(mapping);
    None
}

/// 映射本體：第一次呼叫時開啟，之後直接交回同一份。
fn shared_mapping() -> Option<&'static BridgeMapping> {
    SHARED_MAPPING
        .get_or_init(|| match BridgeMapping::open() {
            Ok(mapping) => Some(mapping),
            Err(e) => {
                log!("bridge: shared memory unavailable: {e}");
                None
            }
        })
        .as_ref()
}

/// 版本不符時把雙方的版本號寫進日誌，只寫第一次。
fn warn_version_mismatch_once(mapping: &BridgeMapping) {
    VERSION_MISMATCH_TOLD.call_once(|| {
        let theirs = mapping.bridge().version.load(Ordering::Relaxed);
        log!(
            "bridge: the app's version {theirs} isn't this plugin's {}: not used",
            westplay_shared::BRIDGE_VERSION
        );
    });
}

/// 心跳多久沒變，主程式便視作已經離開。
const HOST_SILENCE_LIMIT: Duration = Duration::from_secs(2);

/// 上次見到的心跳值，以及它是在何時變成這個值的。
static LAST_HEARTBEAT: Mutex<Option<(u64, Instant)>> = Mutex::new(None);

/// 主程式是否還在運行：心跳在 [`HOST_SILENCE_LIMIT`] 之內變過才算。
pub fn host_alive() -> bool {
    let Some(bridge) = get() else { return false };
    let heartbeat = bridge.host.heartbeat.load(Ordering::Acquire);
    let mut last = LAST_HEARTBEAT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    note_heartbeat(&mut last, heartbeat);
    last.is_some_and(|(_, changed)| changed.elapsed() <= HOST_SILENCE_LIMIT)
}

/// 把今次見到的心跳值記下來。第一次見到的值不能作準——它可能只是主程式
/// 退出後留在共享記憶體裏的舊值——所以先當作早已過期，要等它真的變一次。
fn note_heartbeat(last: &mut Option<(u64, Instant)>, heartbeat: u64) {
    match *last {
        Some((seen, _)) if seen == heartbeat => {}
        None => *last = Some((heartbeat, Instant::now() - HOST_SILENCE_LIMIT)),
        Some(_) => *last = Some((heartbeat, Instant::now())),
    }
}

/// 車機畫面應否顯示在貨車螢幕上：主程式在運行、玩家沒有把它關掉，
/// 而且目前這台貨車是支援的型號。三個條件按此次序短路判斷。
pub fn screen_on() -> bool {
    host_alive()
        && crate::screens::on_supported_truck()
        && get().is_some_and(|shared| shared.host.screen_enabled.load(Ordering::Acquire) == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_silence_limit_stays_two_seconds() {
        assert_eq!(HOST_SILENCE_LIMIT, Duration::from_secs(2));
    }
}
