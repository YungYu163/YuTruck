//! 頁面對遊戲 GPS 路線的變更（地圖搜尋：前往某地、加停靠點、結束路線），
//! 經橋接區（[`RouteBlock`]）傳給遊戲插件，其答覆再傳回頁面。
//! 一次只處理一個請求：下一個請求來到時若前一個尚未答覆，
//! 前一個被後來者取代，並通知頁面。

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use yestplay_shared::{RouteAction, RouteAnswer, RouteBlock};

/// 插件答覆的期限（它會在遊戲下一幀結束時答覆）；
/// 逾時則通知頁面無答覆（無遊戲，或遊戲載入中）。
const 答覆期限: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct RouteChanges {
    待答覆: Option<待答請求>,
}

/// 一個已送出、等待插件答覆的請求。
struct 待答請求 {
    /// 橋接區的請求編號，以及頁面對同一請求的編號。
    橋編號: u32,
    頁面編號: u32,
    送出時刻: Instant,
}

impl RouteChanges {
    /// 請插件變更路線；頁面的請求 `id` 會隨答覆一同回傳。
    /// 若此請求取代了先前未答覆的請求，回傳給頁面的該先前請求答覆。
    pub fn ask(
        &mut self,
        block: &RouteBlock,
        id: u32,
        action: RouteAction,
        node: u64,
        vias: &[u64],
        now: Instant,
    ) -> Option<String> {
        let 被取代 = self.待答覆.take().map(|先前| 答覆訊息(先前.頁面編號, None));
        寫入請求(block, action, node, vias);
        let 橋編號 = block.request.load(Ordering::Relaxed).wrapping_add(1);
        block.request.store(橋編號, Ordering::Release);
        self.待答覆 = Some(待答請求 { 橋編號, 頁面編號: id, 送出時刻: now });
        被取代
    }

    /// 等待中請求的插件答覆（已答覆或逾時時）給頁面的訊息；
    /// 尚未答覆且未逾時、或無等待中請求時回傳 `None`。
    pub fn answer(&mut self, block: &RouteBlock, now: Instant) -> Option<String> {
        let 待答 = self.待答覆.as_ref()?;
        let 訊息 = if block.answered.load(Ordering::Acquire) == 待答.橋編號 {
            答覆訊息(待答.頁面編號, RouteAnswer::from_code(block.answer.load(Ordering::Relaxed)))
        } else if now.duration_since(待答.送出時刻) >= 答覆期限 {
            答覆訊息(待答.頁面編號, None)
        } else {
            return None;
        };
        self.待答覆 = None;
        Some(訊息)
    }
}

/// 把動作、節點與途經點寫入橋接區（請求編號最後才以 Release 寫入，
/// 讓插件看到完整請求；途經點超出容量時截斷）。
fn 寫入請求(block: &RouteBlock, action: RouteAction, node: u64, vias: &[u64]) {
    block.action.store(action as u32, Ordering::Relaxed);
    block.node.store(node, Ordering::Relaxed);
    let 數量 = vias.len().min(block.vias.len());
    for (槽位, &途經點) in block.vias.iter().zip(&vias[..數量]) {
        槽位.store(途經點, Ordering::Relaxed);
    }
    block.via_count.store(數量 as u32, Ordering::Relaxed);
}

/// `{"type":"routeAnswer","id":7,"answer":"done"}`：遊戲對頁面請求 `id` 的答覆；
/// 無答覆時為 `"noAnswer"`（無遊戲、請求被取代、或不認識的答覆）。
fn 答覆訊息(id: u32, answer: Option<RouteAnswer>) -> String {
    let 答覆文字 = match answer {
        Some(RouteAnswer::Done) => "done",
        Some(RouteAnswer::AlreadyThere) => "alreadyThere",
        Some(RouteAnswer::OnJob) => "onJob",
        Some(RouteAnswer::Full) => "full",
        Some(RouteAnswer::NoSuchNode) => "noSuchNode",
        Some(RouteAnswer::Unsupported) => "unsupported",
        Some(RouteAnswer::Unexpected) => "unexpected",
        None => "noAnswer",
    };
    serde_json::json!({ "type": "routeAnswer", "id": id, "answer": 答覆文字 }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64};

    fn 橋接區() -> RouteBlock {
        RouteBlock {
            action: AtomicU32::new(0),
            node: AtomicU64::new(0),
            request: AtomicU32::new(41),
            answered: AtomicU32::new(41),
            answer: AtomicI32::new(0),
            vias: Default::default(),
            via_count: AtomicU32::new(0),
        }
    }

    /// 插件一側：答覆等待中的請求。
    fn 插件答覆(block: &RouteBlock, answer: RouteAnswer) {
        block.answer.store(answer as i32, Ordering::Relaxed);
        block.answered.store(block.request.load(Ordering::Relaxed), Ordering::Release);
    }

    #[test]
    fn 請插件變更並把答覆傳回頁面() {
        let (block, mut 變更, 現在) = (橋接區(), RouteChanges::default(), Instant::now());
        assert_eq!(變更.ask(&block, 7, RouteAction::AddStop, 0x478e_f4c4_cd16_0002, &[], 現在), None);
        assert_eq!(block.action.load(Ordering::Relaxed), RouteAction::AddStop as u32);
        assert_eq!(block.node.load(Ordering::Relaxed), 0x478e_f4c4_cd16_0002);
        assert_eq!(block.request.load(Ordering::Relaxed), 42);
        // 尚未答覆。
        assert_eq!(變更.answer(&block, 現在), None);
        插件答覆(&block, RouteAnswer::OnJob);
        assert_eq!(變更.answer(&block, 現在).as_deref(), Some(r#"{"answer":"onJob","id":7,"type":"routeAnswer"}"#));
        // 只傳回一次。
        assert_eq!(變更.answer(&block, 現在), None);
    }

    #[test]
    fn 無答覆或請求被取代時通知頁面() {
        let (block, mut 變更, 現在) = (橋接區(), RouteChanges::default(), Instant::now());
        變更.ask(&block, 1, RouteAction::Go, 5, &[], 現在);
        assert_eq!(變更.answer(&block, 現在 + 答覆期限 / 2), None);
        let 逾時 = 變更.answer(&block, 現在 + 答覆期限);
        assert_eq!(逾時.as_deref(), Some(r#"{"answer":"noAnswer","id":1,"type":"routeAnswer"}"#));
        變更.ask(&block, 2, RouteAction::Go, 5, &[], 現在);
        let 被取代 = 變更.ask(&block, 3, RouteAction::End, 0, &[], 現在);
        assert_eq!(被取代.as_deref(), Some(r#"{"answer":"noAnswer","id":2,"type":"routeAnswer"}"#));
        插件答覆(&block, RouteAnswer::Done);
        assert_eq!(變更.answer(&block, 現在).as_deref(), Some(r#"{"answer":"done","id":3,"type":"routeAnswer"}"#));
    }
}
