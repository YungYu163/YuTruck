//! 地圖建置的出力程度。預設不佔滿處理器：建置需時數分鐘，玩家期間可能
//! 做其他事，甚至啟動遊戲。高配模式下用約八成執行緒，並在記憶體容許時
//! 同時繪製更多地圖區塊（見 [`Effort`]）；餘下約兩成留給遊戲、同伴程式
//! 與系統，令它們保持反應。工作怎樣分派不影響成品地圖。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};

/// 記憶體是否尚有空間同時處理更多地圖（由呼叫者量度）。
pub type Room = Arc<dyn Fn() -> bool + Send + Sync>;

/// 本次建置的出力設定：呼叫者在建置前設定，只供該次建置（同一時間只建
/// 一份）。`None` 為預設：用約半數處理器，區塊數受其預算所限。
static 全力房間: RwLock<Option<Room>> = RwLock::new(None);

/// 全力建置同時繪製區塊最多佔全機記憶體的比例：五分之四。這不是建置的
/// 硬上限；超過時只是不再同時繪製多於平常數量的區塊。
pub const FULL_SHARE: (u64, u64) = (4, 5);

/// 一個地圖區塊繪製時最多佔用的記憶體（位元組）：最密集的城市區塊在
/// 高度工序約佔半 GB（實測）。只有每條執行緒各預留一份仍不超過
/// [`FULL_SHARE`] 時，才同時啟動更多區塊。
pub const BLOCK_PEAK: u64 = 1 << 29;

/// 讀取目前的全力設定（複製一份房間判斷函數出來，免得持鎖呼叫）。
fn 讀全力房間() -> Option<Room> {
    全力房間.read().unwrap_or_else(|錯誤| 錯誤.into_inner()).clone()
}

/// 寫入或清除全力設定。
fn 寫全力房間(房間: Option<Room>) {
    *全力房間.write().unwrap_or_else(|錯誤| 錯誤.into_inner()) = 房間;
}

/// 本機可用的硬體執行緒數，查不到時當作一條。
fn 本機執行緒數() -> usize {
    std::thread::available_parallelism().map_or(1, |數目| 數目.get())
}

/// 全力模式的執行緒數：約八成（32 條用 25 條），留約兩成給遊戲、同伴
/// 程式與頁面。閒置執行緒會預先領取下一份工作（見下方引導式分包），
/// 使用率因此上升，又不致像「只留一條」般餓死其他程式。一至兩條
/// 執行緒的電腦仍可建置。
fn 全力執行緒數(可用: usize) -> usize {
    (可用 * 4 / 5).max(1)
}

/// 預設模式的執行緒數：一般用一半，低配（八條或以下）用四分之一，
/// 最少一條，令遊戲與同伴程式保持反應；只減並行度，不減細節。
fn 預設執行緒數(可用: usize) -> usize {
    if low_spec(可用) { (可用 / 4).max(1) } else { (可用 / 2).max(1) }
}

/// 低配電腦：八條執行緒或以下。
pub(crate) fn low_spec(available: usize) -> bool {
    available <= 8
}

/// 全力建置的房間判斷：在總記憶體 `total`（位元組）的電腦上，`free`
/// 回報目前可用記憶體（取空閒記憶體與系統尚可借出量兩者較小者）。
/// 當全機用量連同每條執行緒一份區塊峰值（[`BLOCK_PEAK`]）仍低於
/// `total` 的 [`FULL_SHARE`] 時，視為尚有房間。地圖建置與範例程式的
/// 高速模式共用此判斷。
///
/// 若只按建置自身用量量度，會漏計其他程式佔用的記憶體：曾有 15.6 GB
/// 手提電腦被其他程式佔用 6 GB 後，每條執行緒各啟動一個區塊便耗盡
/// 記憶體（玩家有 380 個地圖模組，2026-11-12）。
pub fn room_on(total: u64, free: impl Fn() -> Option<u64> + Send + Sync + 'static) -> Room {
    // 最多為八個密集區塊預留，不按執行緒逐條預留：32 條執行緒若預留
    // 25 × 512 MB，房間判斷幾乎永遠為否，預算永不放寬，處理器使用率
    // 只剩一成多。同時繪製的區塊數本受預算倍率所限，八份峰值已足夠。
    let 預留區塊 = 全力執行緒數(本機執行緒數()).min(8) as u64;
    let 預留位元組 = 預留區塊.saturating_mul(BLOCK_PEAK);
    // 五分之一留給系統與其他程式，不計入建置可用範圍。
    let 保留位元組 = total - total / FULL_SHARE.1 * FULL_SHARE.0;
    // 在比例之外再留一點餘裕給同伴程式、頁面與系統，免得最後幾個區塊
    // 在全機已接近極限時才啟動，令同伴程式無反應（紙面上地圖仍有房間）。
    let 額外餘裕 = (total / 32).clamp(256 << 20, 1 << 30);
    let 門檻 = 預留位元組.saturating_add(保留位元組).saturating_add(額外餘裕);
    Arc::new(move || free().is_some_and(|可用| 可用 > 門檻))
}

/// 全力建置的守衛：約八成執行緒工作，房間容許時同時處理更多區塊。
/// 守衛釋放時自動回復預設。
pub struct Effort(());

impl Effort {
    pub fn full(room: Room) -> Self {
        寫全力房間(Some(room));
        Self(())
    }
}

impl Drop for Effort {
    fn drop(&mut self) {
        寫全力房間(None);
    }
}

/// 一次地圖建置所用的執行緒數。
pub fn for_a_build() -> usize {
    let 可用 = 本機執行緒數();
    if full() { 全力執行緒數(可用) } else { 預設執行緒數(可用) }
}

/// 是否正在全力建置（見 [`Effort::full`]）。
pub(crate) fn full() -> bool {
    讀全力房間().is_some()
}

/// 是否可同時處理多於預算所限的區塊（`surface::Budget`）：只在全力
/// 建置且其房間判斷說尚有空間時才可。
pub(crate) fn room() -> bool {
    讀全力房間().is_some_and(|判斷| 判斷())
}

/// 對 `jobs` 逐項執行 `work`，在建置執行緒上分工，結果按 `jobs` 原有
/// 次序回傳：如同由一條執行緒順序做完。每條執行緒一次領取 `chunk` 項
/// （快速工作用 64，領取成本可忽略；緩慢而不均的工作用 1，例如追蹤
/// 一個模型）；`progress` 會在工作進行期間每秒數次收到已完成比例。
pub(crate) fn in_order_telling<J: Sync, R: Send>(
    jobs: &[J],
    chunk: usize,
    work: impl Fn(&J) -> R + Sync,
    progress: &mut dyn FnMut(f32),
) -> Vec<R> {
    let 每包上限 = chunk.max(1);
    let 下一項 = AtomicUsize::new(0);
    let 已完成 = AtomicUsize::new(0);
    let 包數 = jobs.len().div_ceil(每包上限);
    let 執行緒數 = for_a_build().min(包數.max(1));
    let 工作中 = AtomicUsize::new(執行緒數);
    let mut 各包結果: Vec<(usize, Vec<R>)> = std::thread::scope(|範圍| {
        let 工人: Vec<_> = (0..執行緒數)
            .map(|_| {
                範圍.spawn(|| {
                    let _離場 = Leaving(&工作中);
                    let mut 本人結果 = Vec::new();
                    loop {
                        // 引導式自助分包：剩餘工作越少，領取的包越小，先做完的
                        // 執行緒領取尾部一小包，不必閒等一條慢執行緒做完整包。
                        // 每包只被領取一次，互不重疊，結果保持原有次序。
                        let 已領 = 下一項.load(Ordering::Relaxed);
                        if 已領 >= jobs.len() {
                            break;
                        }
                        let 剩餘 = jobs.len() - 已領;
                        let 包大小 = (剩餘 / (執行緒數 * 8)).clamp(1, 每包上限);
                        let 起點 = 下一項.fetch_add(包大小, Ordering::Relaxed);
                        if 起點 >= jobs.len() {
                            break;
                        }
                        let 本包 = &jobs[起點..(起點 + 包大小).min(jobs.len())];
                        本人結果.push((起點, 本包.iter().map(&work).collect::<Vec<R>>()));
                        已完成.fetch_add(本包.len(), Ordering::Relaxed);
                    }
                    本人結果
                })
            })
            .collect();
        // 只要尚有工人工作便回報進度（不只等完成計數：工人若 panic，
        // 永遠不會把其工作計入完成，見 [`Leaving`]）。
        while any_working(&工作中) {
            progress(已完成.load(Ordering::Relaxed) as f32 / jobs.len().max(1) as f32);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        工人.into_iter().flat_map(|工人| 工人.join().expect("a worker of in_order")).collect()
    });
    progress(1.0);
    各包結果.sort_unstable_by_key(|(起點, _)| *起點);
    各包結果.into_iter().flat_map(|(_, 結果)| 結果).collect()
}

/// 工人結束時（包括 panic）把自己從 `working` 計數中扣除。等待工人時
/// 應等到無人工作為止，不可只等完成計數：panic 的工人永遠不會把工作
/// 計入完成，只等計數會永遠等下去（2026-11-11 檢視發現建置停在某個
/// 比例不動、建置程序不結束、之後的檔案地圖永不生成）。`working`
/// 起始值為工人數目，每位工人一開始便領取自己的守衛。
pub(crate) struct Leaving<'a>(pub(crate) &'a AtomicUsize);

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// 執行緒工作的名額閘門：兩類各自有執行緒的工作共用名額，每項工作
/// 進行時佔用一個，同一時間工作數不超過名額（建置的名額為
/// [`for_a_build`]）。曾有繪製水面的執行緒與處理物件的執行緒各按
/// 建置數目並行，令只用半部電腦的建置用盡全機（2026-11-11 檢視）。
pub(crate) struct Gate {
    空位: Mutex<usize>,
    有空位: Condvar,
}

impl Gate {
    pub(crate) fn new(slots: usize) -> Self {
        Self { 空位: Mutex::new(slots.max(1)), 有空位: Condvar::new() }
    }

    /// 取得一個名額（等到有空位為止）；守衛釋放時自動歸還。
    pub(crate) fn enter(&self) -> Slot<'_> {
        let mut 空位 = self.空位.lock().unwrap_or_else(|錯誤| 錯誤.into_inner());
        while *空位 == 0 {
            空位 = self.有空位.wait(空位).unwrap_or_else(|錯誤| 錯誤.into_inner());
        }
        *空位 -= 1;
        Slot(self)
    }
}

/// [`Gate`] 的一個名額，釋放時歸還（panic 時亦然）。
pub(crate) struct Slot<'a>(&'a Gate);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        *self.0.空位.lock().unwrap_or_else(|錯誤| 錯誤.into_inner()) += 1;
        self.0.有空位.notify_one();
    }
}

/// `working` 所計的工人是否尚有任何一位在工作（見 [`Leaving`]）。
pub(crate) fn any_working(working: &AtomicUsize) -> bool {
    working.load(Ordering::Acquire) > 0
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 會設定出力程度的測試須逐個進行（設定屬整個程序）。
    pub(crate) static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    #[test]
    fn 預設模式留出一半處理器() {
        assert_eq!(預設執行緒數(32), 16);
        assert_eq!(預設執行緒數(12), 6);
        assert_eq!(預設執行緒數(4), 1);
        assert_eq!(預設執行緒數(3), 1);
        assert_eq!(預設執行緒數(8), 2);
        // 一至兩條執行緒的電腦仍可建置。
        assert_eq!(預設執行緒數(2), 1);
        assert_eq!(預設執行緒數(1), 1);
    }

    #[test]
    fn 全力模式留出餘裕並在期間佔用房間() {
        let _輪次 = ONE_AT_A_TIME.lock().unwrap_or_else(|錯誤| 錯誤.into_inner());
        let 可用 = 本機執行緒數();
        assert_eq!(全力執行緒數(32), 25);
        assert_eq!(全力執行緒數(2), 1);
        assert_eq!(全力執行緒數(1), 1);
        assert_eq!(for_a_build(), 預設執行緒數(可用));
        assert!(!room());
        {
            let _全力 = Effort::full(Arc::new(|| true));
            assert_eq!(for_a_build(), 全力執行緒數(可用));
            assert!(room());
        }
        assert_eq!(for_a_build(), 預設執行緒數(可用));
        assert!(!room());
        let _全力 = Effort::full(Arc::new(|| false));
        assert!(!room());
    }

    #[test]
    fn 閘門同時放行不超過名額() {
        let 閘門 = Gate::new(3);
        let 現在 = AtomicUsize::new(0);
        let 最高 = AtomicUsize::new(0);
        std::thread::scope(|範圍| {
            for _ in 0..12 {
                範圍.spawn(|| {
                    for _ in 0..20 {
                        let _名額 = 閘門.enter();
                        let 持有中 = 現在.fetch_add(1, Ordering::SeqCst) + 1;
                        最高.fetch_max(持有中, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_micros(300));
                        現在.fetch_sub(1, Ordering::SeqCst);
                    }
                });
            }
        });
        assert_eq!(最高.load(Ordering::SeqCst), 3);
        assert_eq!(*閘門.空位.lock().unwrap(), 3, "every slot given back");
    }

    #[test]
    fn 結果不論由誰完成都保持原有次序() {
        let 工作: Vec<u64> = (0..10_000).collect();
        for 每包 in [1, 64] {
            let mut 已回報 = Vec::new();
            let 結果 = in_order_telling(
                &工作,
                每包,
                |一項| {
                    // 工作量不均，令執行緒完成次序參差。
                    if 一項 % 97 == 0 {
                        std::thread::sleep(std::time::Duration::from_micros(200));
                    }
                    一項 * 3
                },
                &mut |完成| 已回報.push(完成),
            );
            assert_eq!(結果, 工作.iter().map(|一項| 一項 * 3).collect::<Vec<_>>(), "{每包} at once");
            // 進度只升不跌，最後到達全部完成。
            assert!(已回報.windows(2).all(|一對| 一對[0] <= 一對[1]), "{每包} at once: {已回報:?}");
            assert_eq!(已回報.last(), Some(&1.0));
        }
        assert!(in_order_telling(&[] as &[u64], 64, |一項| *一項, &mut |_| {}).is_empty());
    }

    #[test]
    fn 房間須容得下每條建置執行緒的區塊連同餘裕() {
        let 可用 = 本機執行緒數();
        let 執行緒數 = 全力執行緒數(可用) as u64;
        let 總量 = 64u64 << 30;
        // 每條建置執行緒一份區塊、保留的五分之一與額外餘裕（此大小下為
        // 1 GiB）之外的空閒量：全機所有程式的用量都計算在內。
        let 界線 = 執行緒數 * BLOCK_PEAK + (總量 - 總量 / 5 * 4) + (1 << 30);
        assert!(room_on(總量, move || Some(界線 + 1))());
        assert!(!room_on(總量, move || Some(界線))());
        // 其他程式的用量亦計算在內：15.6 GB 電腦空閒 9.4 GB 時（玩家手提
        // 電腦，2026-11-12），八條執行緒的區塊連同五分之一（4 + 3.1 GB）
        // 容得下，十六條（8 + 3.1 GB）則容不下。
        let 手提總量 = 15_600_000_000u64;
        let 容得下 = |條數: u64| 條數 * BLOCK_PEAK + (手提總量 - 手提總量 / 5 * 4) < 9_400_000_000;
        assert!(容得下(8) && !容得下(16));
        // 查不到可用量：視為沒有額外房間。
        assert!(!room_on(總量, || None)());
    }
}
