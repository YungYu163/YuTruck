//! 工作執行緒隨其控制代碼一同結束：主機的各項監視（天氣、路線、地圖）
//! 各自跑在專屬執行緒上，控制代碼由主機的本次運行持有。運行結束時
//! （WestPlay 停止，或主機重新啟動：駕駛室換到另一張顯示卡、瀏覽器消失）
//! 控制代碼隨之釋放；若執行緒只在傳送失敗時才結束，它在無新訊息可送期間
//! 會與下一輪運行的執行緒並存（玩家日誌，2026-11-07：所有東西各有兩份，
//! 地圖同時被建兩次、寫進同一個資料夾）。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 由工作控制代碼持有：被釋放時，通知其執行緒結束（見 [`Ended`]）。
pub(crate) struct Ending(Arc<AtomicBool>);

/// 工作執行緒一側：查詢其控制代碼是否已消失。
#[derive(Clone)]
pub(crate) struct Ended(Arc<AtomicBool>);

/// 建立一對旗標：控制代碼一側的 [`Ending`] 與執行緒一側的 [`Ended`]。
pub(crate) fn ending() -> (Ending, Ended) {
    let 旗標 = Arc::new(AtomicBool::new(false));
    (Ending(旗標.clone()), Ended(旗標))
}

impl Ended {
    /// 控制代碼是否已經消失。
    pub(crate) fn now(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 執行緒能得知控制代碼已消失() {
        let (ending, ended) = ending();
        let 執行緒 = std::thread::spawn(move || {
            while !ended.now() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });
        drop(ending);
        執行緒.join().unwrap();
    }

    #[test]
    fn 控制代碼未消失前不結束() {
        let (ending, ended) = ending();
        assert!(!ended.now());
        drop(ending);
        assert!(ended.now());
    }
}
