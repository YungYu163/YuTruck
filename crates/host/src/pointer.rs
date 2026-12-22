//! 螢幕互動：玩家按住互動鍵時，插件從遊戲取到的滑鼠輸入（橋樑的 pointer 區塊）
//! 在這裏驅動駕駛室頁面。
//!
//! 游標以頁面像素為座標：不論貨車或鏡頭如何，滑鼠移動就令它在螢幕上走，
//! 按鍵與滾輪以一般滑鼠事件在游標位置送進頁面。游標圖形由主程式（`cursor.rs`）
//! 按這裏給的位置即時畫進交給遊戲的畫面——離屏的 WebView2 不畫系統游標，
//! 頁面自己的游標又顯示得太遲。
//!
//! 移動帶加速度（手慢時精準、手快時迅速橫越螢幕）；按住按鍵後游標先站穩，
//! 直到滑鼠真的拖出一段距離才跟隨，令點擊落在瞄準處，不被按下瞬間的手震帶偏
//! （即觸控螢幕所謂的 tap slop）。

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_MOUSE_EVENT_KIND, COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE, COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
    COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP, COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE,
    COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN, COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP,
    COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS,
    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_RIGHT_BUTTON,
};
use westplay_shared::PointerBlock;
use windows::Win32::Foundation::POINT;

use crate::cursor::Mouse;
use crate::webview::OffscreenWebView;

/// 靜止時每個滑鼠 count 對應的頁面像素（靈敏度 1 時；玩家靈敏度整條曲線一併縮放）。
const RESTING_GAIN: f32 = 1.3;
/// 手速每快 1 count/ms，增益多加的比例……
const SPEED_GAIN_SLOPE: f32 = 0.55;
/// ……加到這個手速（counts/ms）為止，之後增益保持不變。
const GAIN_SPEED_CAP: f32 = 4.0;
/// 移動批次約每幀到一次；間隔比上限更長代表手是從靜止重新起動，下限防除以近零。
const FRAME_GAP_BOUNDS: (Duration, Duration) = (Duration::from_millis(4), Duration::from_millis(50));
/// 按住按鍵時滑鼠要走多遠（頁面像素）游標才開始跟隨：那是拖曳，不是點擊手震。
const DRAG_THRESHOLD_PX: f32 = 10.0;

/// 這個手速（counts/ms）下，每個 count 走多少頁面像素。
fn gain_for_speed(counts_per_ms: f32) -> f32 {
    RESTING_GAIN * (1.0 + SPEED_GAIN_SLOPE * counts_per_ms.clamp(0.0, GAIN_SPEED_CAP))
}

/// 插件自上次更新以來收集到的輸入。
#[derive(Clone, Copy, Debug, Default)]
struct Batch {
    engaged: bool,
    delta_x: i32,
    delta_y: i32,
    wheel_delta: i32,
    held_buttons: u32,
}

/// 送往頁面的一個滑鼠事件：種類加附帶數據（滾輪量，其餘為 0）。
type PageEvent = (COREWEBVIEW2_MOUSE_EVENT_KIND, u32);

pub struct Pointer {
    page_width: f32,
    page_height: f32,
    cursor_x: f32,
    cursor_y: f32,
    speed_scale: f32,
    engaged: bool,
    held_buttons: u32,
    previous_move_at: Option<Instant>,
    /// 按住按鍵但尚未拖動期間，滑鼠已走的距離；`None` 代表不在這個等待狀態。
    drag_distance_so_far: Option<f32>,
    /// 停車鏡頭蓋住螢幕期間有按鍵被按住、至今仍未放開：鏡頭退去後該鍵不算在頁面上按下
    /// （它是在鏡頭畫面上按的）。
    pressed_under_cover: bool,
}

impl Pointer {
    /// 為這個尺寸的頁面建立游標，起點在頁面正中。
    pub fn new(width: u32, height: u32) -> Self {
        let (page_width, page_height) = (width as f32, height as f32);
        Self {
            page_width,
            page_height,
            cursor_x: page_width / 2.0,
            cursor_y: page_height / 2.0,
            speed_scale: 1.0,
            engaged: false,
            held_buttons: 0,
            previous_move_at: None,
            drag_distance_so_far: None,
            pressed_under_cover: false,
        }
    }

    /// 頁面改以另一尺寸排版（`webview::Stage::set_page_place`）時呼叫：
    /// 游標留在螢幕上同一位置，即橫豎方向的比例不變。
    pub fn set_size(&mut self, width: u32, height: u32) {
        let (new_width, new_height) = (width as f32, height as f32);
        self.cursor_x = (self.cursor_x * new_width / self.page_width).clamp(0.0, new_width - 1.0);
        self.cursor_y = (self.cursor_y * new_height / self.page_height).clamp(0.0, new_height - 1.0);
        (self.page_width, self.page_height) = (new_width, new_height);
    }

    /// 游標速度倍率，乘在整條速度曲線上（`settings::Sensitivity`）。
    pub fn set_sensitivity(&mut self, sensitivity: f32) {
        self.speed_scale = sensitivity;
    }

    /// 取走插件自上次呼叫以來收集的指標輸入並送進駕駛室頁面；
    /// 停車鏡頭蓋住螢幕（`covered`）期間一律不送。回傳現在的滑鼠狀態，供繪製游標。
    pub fn update(&mut self, block: &PointerBlock, webview: &OffscreenWebView, covered: bool) -> Mouse {
        let key_held = block.active.load(Ordering::Acquire) == 1;
        let raw_buttons = if key_held { block.buttons.load(Ordering::Acquire) } else { 0 };
        let (engaged, buttons) = self.mask_covered_input(key_held, raw_buttons, covered);
        // 不論頁面收不收都先取走：鏡頭底下的移動不該在鏡頭退去後補送給頁面。
        let batch = Batch {
            engaged,
            delta_x: block.dx.swap(0, Ordering::AcqRel),
            delta_y: block.dy.swap(0, Ordering::AcqRel),
            wheel_delta: block.wheel.swap(0, Ordering::AcqRel),
            held_buttons: buttons,
        };
        let buttons_before = self.held_buttons;
        let events = self.process_batch(batch, Instant::now());
        let modifier_flags = self.modifier_flags();
        let point = POINT { x: self.cursor_x as i32, y: self.cursor_y as i32 };
        for (kind, data) in events {
            let _ = webview.send_mouse(kind, modifier_flags, data, point);
        }
        Mouse {
            active: self.engaged,
            x: self.cursor_x,
            y: self.cursor_y,
            pressed: self.held_buttons & PointerBlock::LEFT != 0,
            used: batch.delta_x != 0 || batch.delta_y != 0 || batch.wheel_delta != 0 || self.held_buttons != buttons_before,
        }
    }

    /// 把插件輸入（互動鍵是否按住 `key_held`、按住的鍵 `buttons`）按停車鏡頭是否蓋住螢幕
    /// （`covered`）過濾成頁面應收到的版本：蓋住期間甚麼都不給（等同放開互動鍵：
    /// 按鍵放開、滑鼠離開頁面、游標隱藏）；鏡頭退去後，蓋住期間按住的鍵在真正放開之前
    /// 不算在頁面上按下（owner 2026-11-13：停車鏡頭底下不收點擊）。
    fn mask_covered_input(&mut self, key_held: bool, buttons: u32, covered: bool) -> (bool, u32) {
        if covered {
            self.pressed_under_cover |= buttons != 0;
            return (false, 0);
        }
        if buttons == 0 {
            self.pressed_under_cover = false;
        }
        (key_held, if self.pressed_under_cover { 0 } else { buttons })
    }

    /// 處理一批輸入，回傳要送往頁面的滑鼠事件（依發生次序）。
    fn process_batch(&mut self, batch: Batch, now: Instant) -> Vec<PageEvent> {
        let mut events = Vec::new();
        if !batch.engaged {
            if self.engaged {
                self.engaged = false;
                self.sync_buttons(0, &mut events);
                events.push((COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE, 0));
            }
            self.previous_move_at = None;
            return events;
        }
        let just_entered = !self.engaged;
        self.engaged = true;

        // 先移動後按鍵：同一批裏手是先動、後按的。
        if self.move_cursor(batch.delta_x, batch.delta_y, now) || just_entered {
            events.push((COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, 0));
        }
        self.sync_buttons(batch.held_buttons, &mut events);
        if batch.wheel_delta != 0 {
            // DirectInput 與 WebView2 都以 120 為一格滾輪，遠離使用者為正。
            events.push((COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL, batch.wheel_delta as u32));
        }
        events
    }

    /// 移動游標（加速度曲線、按住未拖時站穩）。回傳游標是否真的動了。
    fn move_cursor(&mut self, delta_x: i32, delta_y: i32, now: Instant) -> bool {
        if delta_x == 0 && delta_y == 0 {
            return false;
        }
        let (step_x, step_y) = self.scaled_step(delta_x, delta_y, now);

        if let Some(travelled) = self.drag_distance_so_far.as_mut() {
            *travelled += step_x.hypot(step_y);
            if *travelled < DRAG_THRESHOLD_PX {
                return false;
            }
            // 已成拖曳：由此起游標跟隨。
            self.drag_distance_so_far = None;
        }
        let (next_x, next_y) = (
            (self.cursor_x + step_x).clamp(0.0, self.page_width - 1.0),
            (self.cursor_y + step_y).clamp(0.0, self.page_height - 1.0),
        );
        let actually_moved = next_x != self.cursor_x || next_y != self.cursor_y;
        (self.cursor_x, self.cursor_y) = (next_x, next_y);
        actually_moved
    }

    /// 把原始 counts 換算成頁面像素步幅：以距上次移動的時間估手速、查增益曲線、乘靈敏度。
    /// 順帶記下這次移動時刻，供下一批估速。
    fn scaled_step(&mut self, delta_x: i32, delta_y: i32, now: Instant) -> (f32, f32) {
        let counts = (delta_x as f32).hypot(delta_y as f32);
        let gap = self
            .previous_move_at
            .map_or(FRAME_GAP_BOUNDS.1, |previous| now.duration_since(previous))
            .clamp(FRAME_GAP_BOUNDS.0, FRAME_GAP_BOUNDS.1);
        self.previous_move_at = Some(now);
        let gain = gain_for_speed(counts / gap.as_secs_f32() / 1000.0) * self.speed_scale;
        (delta_x as f32 * gain, delta_y as f32 * gain)
    }

    /// 把按鍵狀態同步到 `buttons`：逐鍵比對，變了才發按下／放開事件（左鍵先於右鍵）。
    /// 同時維護拖曳等待狀態：全放開就取消等待；新按下（且不在等待中）就開始計距離。
    fn sync_buttons(&mut self, buttons: u32, events: &mut Vec<PageEvent>) {
        for (bit, press_kind, release_kind) in BUTTON_KINDS {
            if buttons & bit != self.held_buttons & bit {
                self.held_buttons ^= bit;
                events.push((if buttons & bit != 0 { press_kind } else { release_kind }, 0));
            }
        }
        let fresh_press = events.iter().any(|(kind, _)| *kind == LEFT_PRESS_KIND || *kind == RIGHT_PRESS_KIND);
        self.drag_distance_so_far = match (self.held_buttons, self.drag_distance_so_far) {
            (0, _) => None,
            (_, None) if fresh_press => Some(0.0),
            (_, waiting) => waiting,
        };
    }

    /// 目前按住的鍵換成 WebView2 事件要帶的 virtual keys 旗標。
    fn modifier_flags(&self) -> COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS {
        let mut flags = COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE.0;
        if self.held_buttons & PointerBlock::LEFT != 0 {
            flags |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON.0;
        }
        if self.held_buttons & PointerBlock::RIGHT != 0 {
            flags |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_RIGHT_BUTTON.0;
        }
        COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(flags)
    }
}

/// 左右鍵各自的位元、按下事件與放開事件，處理次序固定左先右後。
const BUTTON_KINDS: [(u32, COREWEBVIEW2_MOUSE_EVENT_KIND, COREWEBVIEW2_MOUSE_EVENT_KIND); 2] = [
    (
        PointerBlock::LEFT,
        COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
        COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP,
    ),
    (
        PointerBlock::RIGHT,
        COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN,
        COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP,
    ),
];

const LEFT_PRESS_KIND: COREWEBVIEW2_MOUSE_EVENT_KIND = COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN;
const RIGHT_PRESS_KIND: COREWEBVIEW2_MOUSE_EVENT_KIND = COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taller_page_keeps_the_cursor_where_it_was_on_the_screen() {
        let mut pointer = Pointer::new(1280, 720);
        pointer.cursor_y = 360.0;
        pointer.set_size(1280, 793);
        assert_eq!((pointer.cursor_x, pointer.cursor_y), (640.0, 396.5));
        // 而且留在頁面之內，貼近底部時亦然。
        pointer.cursor_y = 792.0;
        pointer.set_size(1280, 720);
        assert!(pointer.cursor_y <= 719.0);
    }

    fn batch(delta_x: i32, delta_y: i32, buttons: u32) -> Batch {
        Batch { engaged: true, delta_x, delta_y, wheel_delta: 0, held_buttons: buttons }
    }

    #[test]
    fn accelerates_with_hand_speed_up_to_a_limit() {
        assert_eq!(gain_for_speed(0.0), RESTING_GAIN);
        assert!(gain_for_speed(1.0) > gain_for_speed(0.2));
        assert_eq!(gain_for_speed(GAIN_SPEED_CAP), gain_for_speed(GAIN_SPEED_CAP * 10.0));
    }

    #[test]
    fn slow_movement_is_precise_and_fast_movement_covers_more_ground() {
        let start = Instant::now();
        // 同樣 10 counts，距上次移動 50 ms（0.2 counts/ms）或 4 ms（2.5）。
        let travel = |gap_ms| {
            let mut pointer = Pointer::new(1280, 720);
            pointer.process_batch(batch(1, 0, 0), start);
            let before = pointer.cursor_x;
            pointer.process_batch(batch(10, 0, 0), start + Duration::from_millis(gap_ms));
            pointer.cursor_x - before
        };
        let (slow, fast) = (travel(50), travel(4));
        assert!((slow - 10.0 * gain_for_speed(0.2)).abs() < 1e-3, "slow {slow}");
        assert!((fast - 10.0 * gain_for_speed(2.5)).abs() < 1e-3, "fast {fast}");
        assert!(fast > slow * 2.0);
    }

    #[test]
    fn sensitivity_scales_movement() {
        let start = Instant::now();
        let travel = |sensitivity| {
            let mut pointer = Pointer::new(1280, 720);
            pointer.set_sensitivity(sensitivity);
            pointer.process_batch(batch(1, 0, 0), start);
            let before = pointer.cursor_x;
            pointer.process_batch(batch(20, 0, 0), start + Duration::from_millis(20));
            pointer.cursor_x - before
        };
        assert!((travel(2.0) - 2.0 * travel(1.0)).abs() < 1e-3);
    }

    #[test]
    fn a_click_lands_where_it_was_aimed() {
        let now = Instant::now();
        let mut pointer = Pointer::new(1280, 720);
        pointer.process_batch(batch(0, 0, 0), now);
        let events = pointer.process_batch(batch(2, 1, PointerBlock::LEFT), now);
        // 伴隨按下而來的小移動會移動游標（它發生在按下之前）……
        assert_eq!(events.last().map(|event| event.0), Some(LEFT_PRESS_KIND));
        let (x, y) = (pointer.cursor_x, pointer.cursor_y);
        // ……但按住期間的小移動不會。
        let events = pointer.process_batch(batch(3, -2, PointerBlock::LEFT), now);
        assert!(events.is_empty());
        assert_eq!((pointer.cursor_x, pointer.cursor_y), (x, y));
        let events = pointer.process_batch(batch(0, 0, 0), now);
        assert_eq!(events, vec![(COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP, 0)]);
    }

    #[test]
    fn a_drag_moves_the_cursor_once_past_the_slop() {
        let now = Instant::now();
        let mut pointer = Pointer::new(1280, 720);
        pointer.process_batch(batch(0, 0, 0), now);
        pointer.process_batch(batch(0, 0, PointerBlock::LEFT), now);
        let events = pointer.process_batch(batch(40, 0, PointerBlock::LEFT), now);
        assert_eq!(events, vec![(COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, 0)]);
        assert!(pointer.cursor_x > 640.0);
    }

    /// 模擬一次插件輸入（`active`、`buttons`）在鏡頭蓋住或不蓋住時的結果：頁面收到的事件。
    fn under_cover(
        pointer: &mut Pointer,
        active: bool,
        buttons: u32,
        covered: bool,
    ) -> Vec<PageEvent> {
        let (engaged, held_buttons) = pointer.mask_covered_input(active, buttons, covered);
        pointer.process_batch(
            Batch { engaged, delta_x: 5, delta_y: 0, wheel_delta: 120, held_buttons },
            Instant::now(),
        )
    }

    #[test]
    fn the_parking_camera_over_the_screen_takes_its_clicks() {
        let left = PointerBlock::LEFT;
        let mut pointer = Pointer::new(1280, 720);
        under_cover(&mut pointer, true, 0, false);
        under_cover(&mut pointer, true, left, false);
        // 按住期間鏡頭升起：頁面上放開按鍵，滑鼠離開頁面。
        let events = under_cover(&mut pointer, true, left, true);
        assert_eq!(
            events,
            vec![(COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP, 0), (COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE, 0)]
        );
        // 鏡頭底下點擊、移動、滾輪全都到不了頁面。
        assert!(under_cover(&mut pointer, true, 0, true).is_empty());
        assert!(under_cover(&mut pointer, true, left, true).is_empty());
        // 鏡頭退去但按鍵仍按住：滑鼠回來，按鍵不在頁面上按下……
        let events = under_cover(&mut pointer, true, left, false);
        assert!(!events.iter().any(|(kind, _)| *kind == LEFT_PRESS_KIND), "{events:?}");
        assert!(events.contains(&(COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, 0)));
        // ……直到真正放開：之後的按下才是按下。
        under_cover(&mut pointer, true, 0, false);
        let events = under_cover(&mut pointer, true, left, false);
        assert!(events.contains(&(LEFT_PRESS_KIND, 0)), "{events:?}");
    }

    #[test]
    fn the_parking_camera_shown_lately_covers_the_screen() {
        use westplay_shared::{PARKING_SHOWN_FRAMES, parking_camera_shown};
        assert!(!parking_camera_shown(0, 500), "never drawn");
        assert!(parking_camera_shown(500, 500));
        assert!(parking_camera_shown(500, 500 + PARKING_SHOWN_FRAMES));
        assert!(!parking_camera_shown(500, 501 + PARKING_SHOWN_FRAMES));
    }

    #[test]
    fn letting_go_of_the_key_releases_buttons_and_leaves() {
        let now = Instant::now();
        let mut pointer = Pointer::new(1280, 720);
        pointer.process_batch(batch(0, 0, PointerBlock::LEFT), now);
        let events = pointer.process_batch(Batch::default(), now);
        assert_eq!(
            events,
            vec![(COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP, 0), (COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE, 0)]
        );
    }

    #[test]
    fn gain_never_drops_below_resting_for_odd_speeds() {
        assert_eq!(gain_for_speed(-3.0), RESTING_GAIN);
        assert_eq!(gain_for_speed(f32::NEG_INFINITY), RESTING_GAIN);
        assert_eq!(gain_for_speed(f32::INFINITY), gain_for_speed(GAIN_SPEED_CAP));
    }

    #[test]
    fn the_cursor_stops_at_the_page_edges() {
        let now = Instant::now();
        let mut pointer = Pointer::new(1280, 720);
        pointer.process_batch(batch(100_000, 100_000, 0), now);
        assert_eq!((pointer.cursor_x, pointer.cursor_y), (1279.0, 719.0));
        pointer.process_batch(batch(-100_000, -100_000, 0), now);
        assert_eq!((pointer.cursor_x, pointer.cursor_y), (0.0, 0.0));
    }

    #[test]
    fn resizing_to_the_same_size_keeps_the_cursor_put() {
        let mut pointer = Pointer::new(1280, 720);
        pointer.cursor_x = 100.0;
        pointer.cursor_y = 50.0;
        pointer.set_size(1280, 720);
        assert_eq!((pointer.cursor_x, pointer.cursor_y), (100.0, 50.0));
    }

    #[test]
    fn staying_inactive_sends_nothing() {
        let now = Instant::now();
        let mut pointer = Pointer::new(1280, 720);
        // 從未進入：連滾輪與移動都不送。
        let idle = Batch { engaged: false, delta_x: 9, delta_y: 9, wheel_delta: 120, held_buttons: 0 };
        assert!(pointer.process_batch(idle, now).is_empty());
        // 進入後離開，再離開一次：第二次無事件。
        pointer.process_batch(batch(0, 0, 0), now);
        assert_eq!(pointer.process_batch(Batch::default(), now), vec![(COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE, 0)]);
        assert!(pointer.process_batch(Batch::default(), now).is_empty());
    }

    #[test]
    fn the_wheel_passes_through_signed_as_unsigned_bits() {
        let now = Instant::now();
        let mut pointer = Pointer::new(1280, 720);
        let mut rolling = batch(0, 0, 0);
        rolling.wheel_delta = -120;
        let events = pointer.process_batch(rolling, now);
        assert_eq!(events.last(), Some(&(COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL, -120i32 as u32)));
        // 零滾輪不發事件。
        assert!(pointer.process_batch(batch(0, 0, 0), now).is_empty());
    }

    #[test]
    fn both_buttons_release_left_first_and_flags_follow() {
        let now = Instant::now();
        let mut pointer = Pointer::new(1280, 720);
        let events = pointer.process_batch(batch(0, 0, PointerBlock::LEFT | PointerBlock::RIGHT), now);
        assert_eq!(
            events,
            vec![
                (COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, 0),
                (LEFT_PRESS_KIND, 0),
                (RIGHT_PRESS_KIND, 0),
            ]
        );
        assert_eq!(
            pointer.modifier_flags().0,
            COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON.0
                | COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_RIGHT_BUTTON.0
        );
        let events = pointer.process_batch(Batch::default(), now);
        assert_eq!(
            events,
            vec![
                (COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP, 0),
                (COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP, 0),
                (COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE, 0),
            ]
        );
        assert_eq!(pointer.modifier_flags().0, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE.0);
    }

    #[test]
    fn small_held_movements_add_up_into_a_drag() {
        let now = Instant::now();
        let mut pointer = Pointer::new(1280, 720);
        pointer.process_batch(batch(0, 0, PointerBlock::LEFT), now);
        let (start_x, start_y) = (pointer.cursor_x, pointer.cursor_y);
        // 每批只走幾像素：累積未過門檻前游標不動，過了便跟隨。
        let mut moved_at = None;
        for attempt in 0..10 {
            pointer.process_batch(batch(2, 0, PointerBlock::LEFT), now);
            if (pointer.cursor_x, pointer.cursor_y) != (start_x, start_y) {
                moved_at = Some(attempt);
                break;
            }
        }
        assert!(moved_at.is_some(), "accumulated travel should become a drag");
    }
}
