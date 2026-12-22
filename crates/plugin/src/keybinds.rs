//! 玩家自訂的按鍵綁定（來自應用程式設定，經橋接傳入）：音量加、
//! 音量減、播放／暫停，以及畫面亮度減與加。
//!
//! 綁定鍵每次按下，若當時該綁定生效，便計一次數交給應用程式處理。
//! 附帶互動鍵的綁定只在玩家使用畫面時生效（互動鍵按住或切換
//! 開啟）；不附帶的則隨時生效，但玩家正往畫面打字時除外。生效
//! 期間按下的綁定鍵，整次按壓連同放開都不交給遊戲（`keyboard`
//! 模組會來問 [`take_message`] 與 [`taken`]），遊戲不會同時對它
//! 作出反應。綁到滑鼠按鈕的則留給遊戲：遊戲經 DirectInput 讀
//! 滑鼠，其側鍵本來就沒有綁定。
//!
//! 音量鍵還可以長按（按住一秒，見 [`KEYBIND_HOLD_MS`]）：按滿
//! 一秒的那一刻計作長按（應用程式據此切歌）；提前放開則計作
//! 一次短按，在放開時才計數，如車載音響的按鈕——若在按下時便
//! 計短按，每次長按都會先誤觸一次音量。是否生效以按下那一刻
//! 的狀態為準。

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use yestplay_shared::{KEYBIND_COUNT, KEYBIND_HOLD_MS, Keybind, keybind_of};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU,
    VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_SHIFT, VK_XBUTTON2,
};

use crate::{bridge, input, log, typing};

/// 每個綁定的鍵在上一幀是否按下（供邊緣偵測）。
static PREVIOUSLY_DOWN: [AtomicBool; KEYBIND_COUNT] =
    [const { AtomicBool::new(false) }; KEYBIND_COUNT];
/// 每個可長按綁定的追蹤狀態（見 [`Keybind::holds`]）。
static HOLD_TRACKERS: Mutex<[HoldTracker; KEYBIND_COUNT]> =
    Mutex::new([HoldTracker::RELEASED; KEYBIND_COUNT]);

/// 某個虛擬鍵此刻是否物理按下。
fn key_is_down(key: u32) -> bool {
    // SAFETY: 純查詢，沒有指標。
    (unsafe { GetAsyncKeyState(key as i32) }) as u16 & 0x8000 != 0
}

/// 清掉殘留的已認領按壓：放開訊息從未到達的按壓（視窗失去鍵盤
/// 焦點），在鍵實際放開後便告結束。
fn clear_stale_claims() {
    for (key, claimed) in CLAIMED_PRESSES.iter().enumerate() {
        if claimed.load(Ordering::Acquire) && !key_is_down(key as u32) {
            claimed.store(false, Ordering::Release);
        }
    }
}

/// 每幀呼叫一次：把每個生效綁定鍵的新按壓（及長按）計數給應用程式。
pub fn on_frame() {
    let Some(bridge) = bridge::get() else { return };
    let in_game: bool = crate::d3d::game_shown();
    let now: Instant = Instant::now();
    clear_stale_claims();
    let mut trackers = HOLD_TRACKERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for keybind in Keybind::ALL {
        let index: usize = keybind as usize;
        let Some((key, with_interaction_key)) =
            keybind_of(bridge.host.keybinds[index].load(Ordering::Acquire))
        else {
            PREVIOUSLY_DOWN[index].store(false, Ordering::Release);
            trackers[index] = HoldTracker::RELEASED;
            continue;
        };
        let down: bool = key_is_down(key);
        if keybind.holds() {
            let outcome: Option<HoldOutcome> = trackers[index].advance(
                down,
                || in_game && binding_counts(with_interaction_key),
                now,
            );
            match outcome {
                Some(HoldOutcome::Tap) => {
                    bridge.plugin.keybind_presses[index].fetch_add(1, Ordering::AcqRel);
                    log!("keybind {keybind:?} pressed");
                }
                Some(HoldOutcome::LongHold) => {
                    bridge.plugin.keybind_holds[index].fetch_add(1, Ordering::AcqRel);
                    log!("keybind {keybind:?} held");
                }
                None => {}
            }
            continue;
        }
        // 先記錄每幀的鍵狀態，不論這次按壓是否生效。
        if input::newly_down(&PREVIOUSLY_DOWN[index], down)
            && in_game
            && binding_counts(with_interaction_key)
        {
            bridge.plugin.keybind_presses[index].fetch_add(1, Ordering::AcqRel);
            log!("keybind {keybind:?} pressed");
        }
    }
}

/// 可長按的鍵一次按壓的結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoldOutcome {
    /// 在 [`KEYBIND_HOLD_MS`] 之前放開。
    Tap,
    /// 按滿該時長（只計一次，之後按多久都不再計）。
    LongHold,
}

/// 可長按的鍵逐幀追蹤：何時按下、按下時是否生效、長按是否已計。
#[derive(Clone, Copy, Debug)]
struct HoldTracker {
    down_since: Option<Instant>,
    counted_at_press: bool,
    hold_reported: bool,
}

impl HoldTracker {
    const RELEASED: HoldTracker =
        HoldTracker { down_since: None, counted_at_press: false, hold_reported: false };

    /// 鍵在 `now` 是按下還是放開，推進狀態：提前放開返回短按，
    /// 按滿時長返回長按。`counts` 只在按下那一刻詢問。
    fn advance(
        &mut self,
        down: bool,
        counts: impl FnOnce() -> bool,
        now: Instant,
    ) -> Option<HoldOutcome> {
        match (down, self.down_since) {
            (true, None) => {
                *self = HoldTracker {
                    down_since: Some(now),
                    counted_at_press: counts(),
                    hold_reported: false,
                };
                None
            }
            (true, Some(since)) => {
                let long_enough: bool =
                    now.duration_since(since) >= Duration::from_millis(KEYBIND_HOLD_MS);
                if self.counted_at_press && !self.hold_reported && long_enough {
                    self.hold_reported = true;
                    Some(HoldOutcome::LongHold)
                } else {
                    None
                }
            }
            (false, Some(_)) => {
                let outcome: Option<HoldOutcome> =
                    (self.counted_at_press && !self.hold_reported)
                        .then_some(HoldOutcome::Tap);
                *self = HoldTracker::RELEASED;
                outcome
            }
            (false, None) => None,
        }
    }
}

/// 綁定此刻是否生效：畫面開著，且（附帶互動鍵的）畫面使用中，
/// 或（不附帶的）玩家沒有在打字。
fn binding_counts(with_interaction_key: bool) -> bool {
    if !bridge::screen_on() {
        return false;
    }
    if with_interaction_key {
        input::interaction_active()
    } else {
        !typing::typing()
    }
}

/// 屬於畫面的按壓，按虛擬鍵碼索引：生效期間按下，直到放開為止。
/// 整次按壓都不交給遊戲，不只是按下那一下——放開與按住期間的
/// 狀態查詢也一樣，不論期間綁定是否還生效（例如互動鍵先放開）。
/// 在 ATS 1.62，Alt+1 的 1 在 Alt 放開後其放開或狀態仍傳到遊戲，
/// 駕駛室視角便被切走，故必須整段攔下。
static CLAIMED_PRESSES: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];

/// 一則鍵盤訊息的裁決（`key` 為分左右的虛擬鍵碼，`down` 為是否
/// 按下）：遊戲是否被擋下這則訊息。生效期間按下，按壓便歸畫面
/// 所有（見 `CLAIMED_PRESSES`），其後每則訊息都擋下；放開時
/// 按壓歸還。
pub fn take_message(key: u32, down: bool) -> bool {
    let Some(claimed) = CLAIMED_PRESSES.get(key as usize) else { return false };
    if !down {
        return claimed.swap(false, Ordering::AcqRel);
    }
    if bound_and_counting(key) {
        claimed.store(true, Ordering::Release);
    }
    claimed.load(Ordering::Acquire)
}

/// 遊戲輪詢時 `key`（虛擬鍵碼；通用的 Shift／Ctrl／Alt 代表左右
/// 兩邊）此刻是否被擋下：綁定生效的鍵盤鍵，或按壓已歸畫面所有。
pub fn taken(key: u32) -> bool {
    let claimed: bool = side_pair(key).iter().any(|side| {
        CLAIMED_PRESSES
            .get(*side as usize)
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    });
    claimed || bound_and_counting(key)
}

/// `key`（如 [`taken`] 所收）是否綁定了鍵盤鍵且該綁定此刻生效。
fn bound_and_counting(key: u32) -> bool {
    let Some(bridge) = bridge::get() else { return false };
    let pair: [u32; 2] = side_pair(key);
    bridge
        .host
        .keybinds
        .iter()
        .filter_map(|value| keybind_of(value.load(Ordering::Acquire)))
        .any(|(bound, with_interaction_key)| {
            !is_mouse_code(bound) && pair.contains(&bound) && binding_counts(with_interaction_key)
        })
}

/// `key` 代表的鍵：通用的 Shift／Ctrl／Alt 代表左右兩邊，其餘是它自己。
fn side_pair(key: u32) -> [u32; 2] {
    match key {
        k if k == vk_code(VK_SHIFT) => [vk_code(VK_LSHIFT), vk_code(VK_RSHIFT)],
        k if k == vk_code(VK_CONTROL) => [vk_code(VK_LCONTROL), vk_code(VK_RCONTROL)],
        k if k == vk_code(VK_MENU) => [vk_code(VK_LMENU), vk_code(VK_RMENU)],
        k => [k, k],
    }
}

/// 一則訊息中 Shift／Ctrl／Alt 的左右之分（其 `wParam` 是通用碼），
/// 由 `lParam` 判斷：右 Ctrl 與右 Alt 是擴展鍵，右 Shift 有自己的
/// 掃描碼。其他鍵原樣返回。
pub fn sided(key: u32, lparam: isize) -> u32 {
    let extended: bool = (lparam >> 24) & 1 != 0;
    let scancode: isize = (lparam >> 16) & 0xff;
    match key {
        k if k == vk_code(VK_SHIFT) => {
            vk_code(if scancode == 0x36 { VK_RSHIFT } else { VK_LSHIFT })
        }
        k if k == vk_code(VK_CONTROL) => {
            vk_code(if extended { VK_RCONTROL } else { VK_LCONTROL })
        }
        k if k == vk_code(VK_MENU) => {
            vk_code(if extended { VK_RMENU } else { VK_LMENU })
        }
        k => k,
    }
}

fn vk_code(key: VIRTUAL_KEY) -> u32 {
    u32::from(key.0)
}

/// 滑鼠按鈕的虛擬鍵碼：左、右、（取消、）中、後退、前進。
fn is_mouse_code(key: u32) -> bool {
    (1..=vk_code(VK_XBUTTON2)).contains(&key) && key != 3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_messages_shift_ctrl_and_alt_get_their_side() {
        // 右 Alt（AltGr）與右 Ctrl 是擴展鍵。
        assert_eq!(sided(0x12, 1 << 24 | 0x38 << 16), 0xa5);
        assert_eq!(sided(0x12, 0x38 << 16), 0xa4);
        assert_eq!(sided(0x11, 1 << 24 | 0x1d << 16), 0xa3);
        assert_eq!(sided(0x11, 0x1d << 16), 0xa2);
        assert_eq!(sided(0x10, 0x36 << 16), 0xa1);
        assert_eq!(sided(0x10, 0x2a << 16), 0xa0);
        // 其他鍵原樣返回。
        assert_eq!(sided(0x31, 0x02 << 16), 0x31);
    }

    #[test]
    fn the_generic_modifiers_stand_for_both_sides() {
        assert_eq!(side_pair(0x11), [0xa2, 0xa3]);
        assert_eq!(side_pair(0x10), [0xa0, 0xa1]);
        assert_eq!(side_pair(0x12), [0xa4, 0xa5]);
        assert_eq!(side_pair(0x31), [0x31, 0x31]);
    }

    #[test]
    fn a_volume_key_let_go_is_a_press_and_held_a_second_a_hold() {
        let start: Instant = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        // 按下再放開：短按，在放開時計（不是按下時）。
        let mut tracker: HoldTracker = HoldTracker::RELEASED;
        assert_eq!(tracker.advance(true, || true, at(0)), None);
        assert_eq!(tracker.advance(true, || true, at(300)), None);
        assert_eq!(tracker.advance(false, || true, at(320)), Some(HoldOutcome::Tap));
        // 長按：一秒時計長按，只計一次；之後放開不再計短按。
        assert_eq!(tracker.advance(true, || true, at(1000)), None);
        assert_eq!(tracker.advance(true, || true, at(1990)), None);
        assert_eq!(tracker.advance(true, || true, at(2000)), Some(HoldOutcome::LongHold));
        assert_eq!(tracker.advance(true, || true, at(6000)), None);
        assert_eq!(tracker.advance(false, || true, at(6100)), None);
        // 在不生效時按下（畫面未開）：兩者都不計。
        assert_eq!(tracker.advance(true, || false, at(7000)), None);
        assert_eq!(tracker.advance(true, || true, at(9500)), None);
        assert_eq!(tracker.advance(false, || true, at(9600)), None);
        // 一直放開：無事。
        assert_eq!(tracker.advance(false, || true, at(9700)), None);
    }

    #[test]
    fn a_press_of_yestplays_is_kept_from_the_game_to_its_release() {
        // 這裡沒有橋接，沒有綁定生效：按 2 不歸畫面，遊戲照收。
        assert!(!take_message(0x32, true) && !take_message(0x32, false));
        // 按 1 時已歸畫面：其重複訊息、狀態與放開都擋下，不論
        // 當時綁定是否還生效；放開之後再無攔截。
        CLAIMED_PRESSES[0x31].store(true, Ordering::Release);
        assert!(take_message(0x31, true));
        assert!(taken(0x31));
        assert!(take_message(0x31, false));
        assert!(!taken(0x31) && !take_message(0x31, false) && !take_message(0x31, true));
        // 超出虛擬鍵碼範圍的鍵不攔截。
        assert!(!take_message(256, true) && !take_message(256, false));
    }

    #[test]
    fn tells_mouse_buttons_from_keys() {
        assert!(is_mouse_code(0x05) && is_mouse_code(0x06) && is_mouse_code(0x04));
        assert!(is_mouse_code(0x01) && is_mouse_code(0x02));
        assert!(!is_mouse_code(0x03) && !is_mouse_code(0x31) && !is_mouse_code(0xa4));
        assert!(!is_mouse_code(0x00) && !is_mouse_code(0x07));
    }
}
