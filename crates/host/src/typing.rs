//! 玩家自己鍵盤的輸入（橋接區的 `TypingBlock`）：把頁面的欄位選取狀態
//! 傳給遊戲插件，把插件按鍵打出的內容傳回頁面；Ctrl+V 的貼上內容
//! 由電腦剪貼簿補上（插件在遊戲內不讀剪貼簿）。

use yestplay_shared::{TypedKey, TypingState};
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;

/// 一次貼上最多帶入的文字量（駕駛室欄位只有一行長）。
const 貼上上限: usize = 500;

/// 累積中的輸入事件：連續字元先攢成一段文字，特殊鍵則各自成事件。
#[derive(Default)]
struct 事件收集 {
    事件: Vec<serde_json::Value>,
    文字: String,
}

impl 事件收集 {
    /// 把攢著的文字收尾成一個文字事件（空文字不產生事件）。
    fn 收尾文字(&mut self) {
        if !self.文字.is_empty() {
            self.事件.push(serde_json::json!({ "text": std::mem::take(&mut self.文字) }));
        }
    }

    /// 加入一個具名按鍵事件；先收尾攢著的文字，保住先後次序。
    fn 加入按鍵(&mut self, 名稱: &str) {
        self.收尾文字();
        self.事件.push(serde_json::json!({ "key": 名稱 }));
    }
}

/// `{"type":"typed","events":[{"text":"ab"},{"key":"backspace"},...]}`：
/// 插件按鍵打出的內容（`codes` 由舊到新：字元連成一段、按鍵以名稱表示、
/// 貼上以 `paste` 給出的文字表示）；無內容時回傳 `None`。
pub fn typed_message(codes: &[u32], paste: impl Fn() -> Option<String>) -> Option<String> {
    let mut 收集 = 事件收集::default();
    // 組字同步段落（ImeSyncStart..ImeSyncEnd）可能跨幀切開，
    // 未完段落留待下一批代碼接續。
    thread_local! {
        static 同步段落: std::cell::RefCell<Option<Vec<String>>> =
            const { std::cell::RefCell::new(None) };
    }
    for &代碼 in codes {
        match TypedKey::from_code(代碼) {
            Some(TypedKey::ImeSyncStart) => {
                同步段落.with(|段落| *段落.borrow_mut() = Some(vec![String::new()]));
            }
            Some(TypedKey::ImeSyncSep) => {
                同步段落.with(|段落| {
                    if let Some(部分) = 段落.borrow_mut().as_mut() {
                        部分.push(String::new());
                    }
                });
            }
            Some(TypedKey::ImeSyncEnd) => {
                let 部分: Vec<String> =
                    同步段落.with(|段落| 段落.borrow_mut().take()).unwrap_or_default();
                收集.收尾文字();
                let 組字: &str = 部分.first().map(String::as_str).unwrap_or("");
                let 候選: Vec<&str> =
                    部分.iter().skip(1).map(String::as_str).collect();
                收集.事件.push(serde_json::json!({
                    "ime": { "compose": 組字, "candidates": 候選 }
                }));
            }
            Some(TypedKey::Paste) => {
                收集.收尾文字();
                if let Some(貼上文字) = paste().map(|文字| 整理成一行(&文字)).filter(|文字| !文字.is_empty()) {
                    收集.事件.push(serde_json::json!({ "text": 貼上文字 }));
                }
            }
            Some(TypedKey::Backspace) => 收集.加入按鍵("backspace"),
            Some(TypedKey::WordBackspace) => 收集.加入按鍵("wordBackspace"),
            Some(TypedKey::Enter) => 收集.加入按鍵("enter"),
            Some(TypedKey::Escape) => 收集.加入按鍵("escape"),
            None => {
                if let Some(字元) = char::from_u32(代碼) {
                    let 在同步中: bool = 同步段落.with(|段落| {
                        if let Some(部分) = 段落.borrow_mut().as_mut() {
                            if let Some(尾) = 部分.last_mut() {
                                尾.push(字元);
                            }
                            true
                        } else {
                            false
                        }
                    });
                    if !在同步中 {
                        收集.文字.push(字元);
                    }
                }
            }
        }
    }
    收集.收尾文字();
    (!收集.事件.is_empty()).then(|| serde_json::json!({ "type": "typed", "events": 收集.事件 }).to_string())
}

/// `{"type":"typingState","state":"typing"}`：玩家鍵盤是否輸入到選取的欄位
/// （`off`：未選取；`paused`：已選取，但按鍵歸遊戲使用）。
pub fn state_message(state: TypingState) -> String {
    let 狀態文字 = match state {
        TypingState::Off => "off",
        TypingState::Typing => "typing",
        TypingState::Paused => "paused",
    };
    serde_json::json!({ "type": "typingState", "state": 狀態文字 }).to_string()
}

/// 把貼上文字整理成一行：換行與定位字元改為空格、最多 [`貼上上限`] 字元、
/// 去除其他控制字元，最後修剪首尾空白。
fn 整理成一行(文字: &str) -> String {
    let 一行: String = 文字
        .chars()
        .map(|字元| if matches!(字元, '\r' | '\n' | '\t') { ' ' } else { 字元 })
        .filter(|字元| !字元.is_control())
        .take(貼上上限)
        .collect();
    一行.trim().to_owned()
}

/// 電腦剪貼簿中的文字（如有）。
pub fn clipboard_text() -> Option<String> {
    // 安全前提：剪貼簿在同一執行緒上開啟與關閉，資料只在鎖定期間讀取，
    // 且只讀區塊自身大小之內（其文字以空字元結尾，但其他程式的未必）。
    unsafe {
        OpenClipboard(None).ok()?;
        let 文字 = 讀取剪貼簿文字();
        let _ = CloseClipboard();
        文字
    }
}

/// 讀取已開啟剪貼簿中的 Unicode 文字。
///
/// # 安全前提
/// 呼叫者須已在本執行緒開啟剪貼簿，且在讀取期間保持開啟。
unsafe fn 讀取剪貼簿文字() -> Option<String> {
    // 安全前提：剪貼簿已開啟；資料只在鎖定期間、且只在區塊大小之內讀取。
    unsafe {
        let HANDLE(資料) = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
        let 記憶體 = HGLOBAL(資料);
        let 起點 = GlobalLock(記憶體) as *const u16;
        if 起點.is_null() {
            return None;
        }
        let 單位數 = GlobalSize(記憶體) / size_of::<u16>();
        let 長度 = (0..單位數).take_while(|&索引| *起點.add(索引) != 0).count();
        let 文字 = String::from_utf16_lossy(std::slice::from_raw_parts(起點, 長度));
        let _ = GlobalUnlock(記憶體);
        Some(文字)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn 代碼們(文字: &str) -> Vec<u32> {
        文字.chars().map(u32::from).collect()
    }

    #[test]
    fn 把打出的內容傳給頁面() {
        let mut 輸入 = 代碼們("Kok");
        輸入.push(TypedKey::Backspace as u32);
        輸入.extend(代碼們("kola"));
        輸入.push(TypedKey::Enter as u32);
        let 訊息 = typed_message(&輸入, || None).unwrap();
        assert_eq!(
            訊息,
            r#"{"events":[{"text":"Kok"},{"key":"backspace"},{"text":"kola"},{"key":"enter"}],"type":"typed"}"#
        );
        assert_eq!(typed_message(&[], || None), None);
    }

    #[test]
    fn 貼上剪貼簿時整理成一行() {
        let 貼上 = [TypedKey::Paste as u32];
        let 訊息 = typed_message(&貼上, || Some("  Never Gonna\r\nGive\tYou Up \n".into())).unwrap();
        assert_eq!(訊息, r#"{"events":[{"text":"Never Gonna  Give You Up"}],"type":"typed"}"#);
        // 剪貼簿無內容時不產生輸入。
        assert_eq!(typed_message(&貼上, || None), None);
        assert_eq!(整理成一行(&"x".repeat(900)).len(), 貼上上限);
    }

    #[test]
    fn 說明鍵盤是否輸入中() {
        assert_eq!(state_message(TypingState::Paused), r#"{"state":"paused","type":"typingState"}"#);
        assert_eq!(state_message(TypingState::Off), r#"{"state":"off","type":"typingState"}"#);
        assert_eq!(state_message(TypingState::Typing), r#"{"state":"typing","type":"typingState"}"#);
    }
}
