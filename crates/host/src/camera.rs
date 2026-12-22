//! 判斷遊戲鏡頭是否已離開駕駛室，供車外時把音樂做成隔牆傳入的效果。
//!
//! SDK 不會直接告知目前使用哪個鏡頭；但鏡頭在駕駛室內時，無論玩家望向何處，
//! 遊戲每一幀都會繪製中控畫面（插件可由畫面紋理的幀號推進得知）。鏡頭在車外
//! 則不會繪製，連續數幀未見繪製即可判定在車外。平板本身不算：玩家望開時
//! 遊戲會略過平板，但鏡頭仍在室內；因此儀表板上另有標記一併繪製，兩者任一
//! 被繪製都算駕駛室仍在畫面中。
//!
//! 車外距離由插件讀到的鏡頭世界座標，與司機頭部位置（駕駛室轉軸加頭部偏移，
//! 再按貨車當下的位置與姿態換算到世界座標）之間的距離得出。

/// 駕駛室畫面連續多少幀未被繪製，才判定鏡頭在車外（室內偶爾也會漏一兩幀）。
pub const OUTSIDE_AFTER_FRAMES: u64 = 4;

/// 鏡頭位置的追蹤狀態：記住目前貨車、畫面最後繪製的幀，以及上次判定。
#[derive(Default)]
pub struct Camera {
    truck_id: String,
    last_drawn_frame: u64,
    screen_seen: bool,
    was_outside: bool,
}

impl Camera {
    /// 目前鏡頭是否在車外：同一輛貨車的畫面曾被繪製、最近數幀卻沒有，且電器已開啟。
    /// 從未繪製過的貨車永遠不算車外；遊戲暫停期間維持暫停前的判定，因為選單會遮住
    /// 駕駛室，切換選單時甚至可能在車外繪製出駕駛室，都不能作準。
    pub fn outside(&mut self, truck: &str, screen_frame: u64, game_frame: u64, electrics: bool, paused: bool) -> bool {
        if self.truck_id != truck {
            self.truck_id = truck.to_owned();
            self.screen_seen = false;
            self.last_drawn_frame = screen_frame;
            self.was_outside = false;
        }
        if screen_frame != self.last_drawn_frame {
            self.last_drawn_frame = screen_frame;
            self.screen_seen = true;
        }
        let undrawn = frame_gap(game_frame, screen_frame) > OUTSIDE_AFTER_FRAMES;
        if !paused {
            self.was_outside = self.screen_seen && electrics && undrawn;
        }
        self.was_outside
    }

    /// 鏡頭在車外時與司機頭部的距離（米）；在室內或鏡頭位置未知時為 `None`。
    pub fn distance(telemetry: &yestplay_shared::Telemetry, outside: bool) -> Option<f64> {
        if !outside || !telemetry.camera_known {
            return None;
        }
        let truck = CabFrame::from_telemetry(telemetry);
        let camera = [telemetry.camera_x as f64, telemetry.camera_y as f64, telemetry.camera_z as f64];
        let head = [
            telemetry.cabin_x as f64 + telemetry.head_x as f64,
            telemetry.cabin_y as f64 + telemetry.head_y as f64,
            telemetry.cabin_z as f64 + telemetry.head_z as f64,
        ];
        let seat = truck.point_in_world(head);
        Some(camera.iter().zip(seat).map(|(c, s)| (c - s).powi(2)).sum::<f64>().sqrt())
    }
}

/// 遊戲暫停期間，判斷選單是否已經消失、靜止畫面已回到貨車。
/// 遊戲在選單消失後約 1.5 秒才回報恢復運行，音樂應隨畫面回來即恢復；
/// 室內鏡頭下，選單會遮住駕駛室、消失時重新繪製，據此判定。車外則永不判定，
/// 因為切換選單也可能繪製駕駛室。
#[derive(Default)]
pub struct MenuGone {
    was_hidden: bool,
    has_gone: bool,
}

impl MenuGone {
    /// 選單現在是否已消失（`paused` 為遊戲暫停狀態，`drawn` 為駕駛室最近有否繪製，
    /// `outside` 為暫停期間保持的鏡頭判定）。
    pub fn update(&mut self, paused: bool, drawn: bool, outside: bool) -> bool {
        if !paused {
            *self = Self::default();
        } else if outside {
            self.has_gone = false;
        } else if !drawn {
            (self.was_hidden, self.has_gone) = (true, false);
        } else if self.was_hidden {
            self.has_gone = true;
        }
        self.has_gone
    }
}

/// 駕駛室最後被繪製的遊戲幀：中控畫面與儀表板標記兩者較遲的一個。
pub fn drawn_frame(screen_frame: u64, cab_frame: u64) -> u64 {
    screen_frame.max(cab_frame)
}

/// 駕駛室畫面在最近數幀內有否被繪製。
pub fn drawn(screen_frame: u64, game_frame: u64) -> bool {
    frame_gap(game_frame, screen_frame) <= OUTSIDE_AFTER_FRAMES
}

/// 貨車在世界中的位置與姿態（SDK 定義：航向繞上軸、由上看逆時針、0 為前方即 -z；
/// 俯仰向上為正；橫滾向前看逆時針為正；角度以圈為單位換算成弧度）。
struct CabFrame {
    origin: [f64; 3],
    heading: f64,
    pitch: f64,
    roll: f64,
}

impl CabFrame {
    fn from_telemetry(telemetry: &yestplay_shared::Telemetry) -> Self {
        let turn = |t: f32| t as f64 * std::f64::consts::TAU;
        Self {
            origin: [telemetry.x, telemetry.y, telemetry.z],
            heading: turn(telemetry.heading),
            pitch: turn(telemetry.pitch),
            roll: turn(telemetry.roll),
        }
    }

    fn point_in_world(&self, point: [f64; 3]) -> [f64; 3] {
        let [x, y, z] = point;
        let (x, y) = spin(x, y, self.roll);
        let (y, z) = spin(y, z, self.pitch);
        let (x, z) = spin_reversed(x, z, self.heading);
        [x + self.origin[0], y + self.origin[1], z + self.origin[2]]
    }

    
    #[cfg(test)]
    fn point_in_truck(&self, point: [f64; 3]) -> [f64; 3] {
        let [x, y, z] = [point[0] - self.origin[0], point[1] - self.origin[1], point[2] - self.origin[2]];
        let (x, z) = spin(x, z, -self.heading);
        let (y, z) = spin(y, z, -self.pitch);
        let (x, y) = spin(x, y, -self.roll);
        [x, y, z]
    }
}

/// 平面內旋轉一對座標：第一軸乘餘弦減第二軸乘正弦，第二軸反之。運算次序與原式逐項相同。
fn spin(first: f64, second: f64, angle: f64) -> (f64, f64) {
    (
        first * angle.cos() - second * angle.sin(),
        first * angle.sin() + second * angle.cos(),
    )
}

/// 航向軸的旋轉：正弦項符號與 [`spin`] 相反，對應 SDK 航向的定義方向。
fn spin_reversed(first: f64, second: f64, angle: f64) -> (f64, f64) {
    (
        first * angle.cos() + second * angle.sin(),
        -first * angle.sin() + second * angle.cos(),
    )
}

/// 兩幀之間相隔多少幀（不倒退計）。
fn frame_gap(later: u64, earlier: u64) -> u64 {
    later.saturating_sub(earlier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_has_gone_once_the_cab_shows_again_in_its_pause() {
        let mut menu = MenuGone::default();
        assert!(!menu.update(true, true, false));
        assert!(!menu.update(true, false, false));
        assert!(menu.update(true, true, false));
        assert!(!menu.update(true, false, false));
        assert!(menu.update(true, true, false));
        assert!(!menu.update(false, true, false));
        assert!(!menu.update(true, false, true));
        assert!(!menu.update(true, true, true));
        assert!(!menu.update(true, false, true));
        assert!(!menu.update(true, true, true));
    }

    fn nearly_same(a: [f64; 3], b: [f64; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
    }

    #[test]
    fn turns_a_trucks_point_into_the_world_as_the_sdk_turns_it_and_back() {
        let left = CabFrame { origin: [0.0; 3], heading: std::f64::consts::FRAC_PI_2, pitch: 0.0, roll: 0.0 };
        assert!(nearly_same(left.point_in_world([0.0, 0.0, -1.0]), [-1.0, 0.0, 0.0]));
        let up = CabFrame { origin: [0.0; 3], heading: 0.0, pitch: 0.3, roll: 0.0 };
        let forward = up.point_in_world([0.0, 0.0, -1.0]);
        assert!(forward[1] > 0.29 && forward[2] < -0.9);
        let pose = CabFrame { origin: [25825.7, 19.5, 57950.0], heading: 2.1, pitch: -0.05, roll: 0.02 };
        let point = [-0.7, 2.6, -1.9];
        assert!(nearly_same(pose.point_in_truck(pose.point_in_world(point)), point));
    }

    #[test]
    fn measures_the_cameras_distance_from_the_drivers_head_as_the_truck_turns() {
        let mut telemetry = yestplay_shared::Telemetry {
            x: 1000.0,
            z: 2000.0,
            heading: 0.687,
            camera_known: true,
            cabin_y: 1.02,
            cabin_z: -2.59,
            head_x: -0.72,
            head_y: 1.66,
            head_z: 0.78,
            ..Default::default()
        };
        let at = |telemetry: &yestplay_shared::Telemetry, point: [f64; 3]| {
            CabFrame::from_telemetry(telemetry).point_in_world(point).map(|v| v as f32)
        };
        [telemetry.camera_x, telemetry.camera_y, telemetry.camera_z] = at(&telemetry, [0.0, 6.13, 12.77]);
        let far = Camera::distance(&telemetry, true).unwrap();
        assert!((far - 15.0).abs() < 0.1, "{far}");
        [telemetry.camera_x, telemetry.camera_y, telemetry.camera_z] = at(&telemetry, [0.0, 3.66, 5.16]);
        let near = Camera::distance(&telemetry, true).unwrap();
        assert!(near < far && (near - 7.1).abs() < 0.1, "{near}");
        telemetry.heading += 0.25;
        telemetry.x += 30.0;
        [telemetry.camera_x, telemetry.camera_y, telemetry.camera_z] = at(&telemetry, [-0.72, 2.68, -8.91]);
        let front = Camera::distance(&telemetry, true).unwrap();
        assert!((front - 7.1).abs() < 0.1, "{front}");
        assert_eq!(Camera::distance(&telemetry, false), None);
        telemetry.camera_known = false;
        assert_eq!(Camera::distance(&telemetry, true), None);
    }

    const TRUCK_ID: &str = "vehicle.scania.s_2016";

    fn observe_frames(camera: &mut Camera, game: &mut u64, screen: &mut u64, frames: u64, drawn: bool) -> bool {
        let mut outside = false;
        for _ in 0..frames {
            *game += 1;
            if drawn {
                *screen = *game;
            }
            outside = camera.outside(TRUCK_ID, *screen, *game, true, false);
        }
        outside
    }

    #[test]
    fn is_outside_a_few_frames_after_the_cabs_screen_goes_undrawn_and_inside_as_soon_as_its_drawn() {
        let (mut camera, mut game, mut screen) = (Camera::default(), 100, 0);
        assert!(!observe_frames(&mut camera, &mut game, &mut screen, 120, true));
        assert!(!observe_frames(&mut camera, &mut game, &mut screen, OUTSIDE_AFTER_FRAMES, false));
        assert!(observe_frames(&mut camera, &mut game, &mut screen, 1, false));
        assert!(observe_frames(&mut camera, &mut game, &mut screen, 300, false));
        assert!(!observe_frames(&mut camera, &mut game, &mut screen, 1, true));
        assert!(!observe_frames(&mut camera, &mut game, &mut screen, 2, false));
    }

    #[test]
    fn is_in_the_cab_while_its_mark_is_drawn_with_the_tablet_looked_away_from() {
        let (mut camera, mut game, mut screen, mut mark) = (Camera::default(), 100, 0, 0);
        for _ in 0..60 {
            game += 1;
            (screen, mark) = (game, game);
            assert!(!camera.outside(TRUCK_ID, drawn_frame(screen, mark), game, true, false));
        }
        for _ in 0..300 {
            game += 1;
            mark = game;
            assert!(!camera.outside(TRUCK_ID, drawn_frame(screen, mark), game, true, false));
        }
        game += OUTSIDE_AFTER_FRAMES + 1;
        assert!(camera.outside(TRUCK_ID, drawn_frame(screen, mark), game, true, false));
    }

    #[test]
    fn stays_where_it_was_while_the_game_is_paused() {
        let (mut camera, mut game, mut screen) = (Camera::default(), 100, 0);
        observe_frames(&mut camera, &mut game, &mut screen, 60, true);
        assert!(observe_frames(&mut camera, &mut game, &mut screen, 10, false));
        for _ in 0..300 {
            game += 1;
            assert!(camera.outside(TRUCK_ID, screen, game, true, true));
        }
        assert!(observe_frames(&mut camera, &mut game, &mut screen, 1, false));
        assert!(!observe_frames(&mut camera, &mut game, &mut screen, 60, true));
        for _ in 0..300 {
            game += 1;
            assert!(!camera.outside(TRUCK_ID, screen, game, true, true));
        }
        assert!(observe_frames(&mut camera, &mut game, &mut screen, 10, false));
        for drawn in [true, true, false, true, false, false, true] {
            game += 1;
            if drawn {
                screen = game;
            }
            assert!(camera.outside(TRUCK_ID, screen, game, true, true));
        }
        assert!(!observe_frames(&mut camera, &mut game, &mut screen, 1, true));
    }

    #[test]
    fn never_outside_without_the_screen_to_go_by() {
        let mut camera = Camera::default();
        camera.outside("vehicle.man.tgx", 0, 10, true, false);
        assert!(!camera.outside("vehicle.man.tgx", 0, 500, true, false));
        camera.outside(TRUCK_ID, 1, 1, true, false);
        camera.outside(TRUCK_ID, 2, 2, true, false);
        assert!(!camera.outside(TRUCK_ID, 2, 500, false, false));
        assert!(!camera.outside(TRUCK_ID, 2, 500, true, true));
        assert!(camera.outside(TRUCK_ID, 2, 500, true, false));
        assert!(!camera.outside("vehicle.daf.2021", 2, 900, true, false));
    }

    #[test]
    fn drawn_boundary_is_exactly_the_frame_allowance() {
        assert!(drawn(100, 100 + OUTSIDE_AFTER_FRAMES));
        assert!(!drawn(100, 100 + OUTSIDE_AFTER_FRAMES + 1));
        assert_eq!(drawn_frame(7, 9), 9);
        assert_eq!(drawn_frame(9, 7), 9);
        assert!(drawn(500, 100));
    }

}
