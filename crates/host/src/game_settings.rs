//! 玩家在遊戲中的鏡頭設定，讓 YouTube 的聲音隨遊戲轉動鏡頭而轉向：
//! 鏡頭隨方向盤轉動（「steering-follow camera rotation」開關與其倍率）。
//! 遊戲把這些設定存在玩家設定檔的 `config_local.cfg` 中
//! （`uset g_cam_steering "1"`、`uset g_cam_steering_value "1.0"`）；
//! 使用中的設定檔是最後寫入的那個。每隔一段時間重新讀取，
//! 讓遊戲選單中的變更能即時生效。

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

/// 倍率為 100% 時，方向盤打滿讓車內鏡頭轉動的角度（度）。
/// 遊戲未公開此數值，依遊戲內實際觀感取 45（左右各 45 度）。
pub const STEERING_LOOK_DEGREES: f32 = 45.0;

/// 重新讀取設定的間隔。
const 重讀間隔: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraSettings {
    /// 鏡頭是否隨方向盤轉動，以及轉動幅度（1.0 即遊戲的 100%）。
    pub steering: bool,
    pub steering_multiplier: f32,
}

impl Default for CameraSettings {
    /// 遊戲本身的預設值。
    fn default() -> Self {
        Self { steering: true, steering_multiplier: 1.0 }
    }
}

impl CameraSettings {
    /// 此方向盤角度下鏡頭轉了多少（SDK 的值域 -1 至 1，逆時針為正），
    /// 以逆時針圈數表示（與頭部朝向同一口徑）。
    pub fn steering_turn(&self, steering: f32) -> f32 {
        if !self.steering || !steering.is_finite() {
            return 0.0;
        }
        steering.clamp(-1.0, 1.0) * self.steering_multiplier * STEERING_LOOK_DEGREES / 360.0
    }

    /// 從設定檔文字（`uset 名稱 "值"` 逐行）讀出設定；未提及處用預設值。
    fn 從文字讀取(文字: &str) -> Self {
        let mut 設定 = Self::default();
        for 行 in 文字.lines() {
            let Some((名稱, 值)) = 解析設定行(行) else { continue };
            match 名稱 {
                "g_cam_steering" => 設定.steering = 值 != "0",
                "g_cam_steering_value" => {
                    if let Some(倍率) = 解析倍率(值) {
                        設定.steering_multiplier = 倍率;
                    }
                }
                _ => {}
            }
        }
        設定
    }
}

/// 解析一行 `uset 名稱 "值"`；不符合此形狀的行回傳 `None`。
/// 值兩端的引號會被去掉（與原行為相同：去掉所有首尾引號字元）。
fn 解析設定行(行: &str) -> Option<(&str, &str)> {
    let mut 詞 = 行.split_whitespace();
    if 詞.next() != Some("uset") {
        return None;
    }
    let (名稱, 值) = (詞.next()?, 詞.next()?);
    Some((名稱, 值.trim_matches('"')))
}

/// 解析倍率：必須是有限浮點數，並夾在 0.0 至 4.0 之間；否則回傳 `None`。
fn 解析倍率(值: &str) -> Option<f32> {
    let 倍率 = 值.parse::<f32>().ok()?;
    倍率.is_finite().then(|| 倍率.clamp(0.0, 4.0))
}

/// 設定持有者：每隔 [`重讀間隔`] 重新讀取一次。
pub struct GameSettings {
    目前設定: CameraSettings,
    上次讀取: Option<Instant>,
}

impl GameSettings {
    pub fn new() -> Self {
        Self { 目前設定: CameraSettings::default(), 上次讀取: None }
    }

    /// 取得目前鏡頭設定；距上次讀取夠久時先重新讀取。
    /// 讀不到設定檔時保留先前設定（但仍更新讀取時間，與原行為相同）。
    pub fn camera(&mut self) -> CameraSettings {
        if self.上次讀取.is_none_or(|時刻| 時刻.elapsed() >= 重讀間隔) {
            self.上次讀取 = Some(Instant::now());
            if let Some(文字) = 最新設定檔路徑().and_then(|路徑| std::fs::read_to_string(路徑).ok()) {
                self.目前設定 = CameraSettings::從文字讀取(&文字);
            }
        }
        self.目前設定
    }
}

/// 兩個遊戲（ETS2、ATS；Steam 與本機）所有設定檔中，
/// 最後寫入的那個 `config_local.cfg`。
fn 最新設定檔路徑() -> Option<PathBuf> {
    // 文件資料夾位置不一：Windows 的與 OneDrive 的都可能放有遊戲資料夾。
    let mut 最新: Option<(SystemTime, PathBuf)> = None;
    for 遊戲 in yestplay_setup::game::Kind::ALL {
        for 文件夾 in yestplay_setup::places::documents_folders(遊戲) {
            for 類別 in ["steam_profiles", "profiles"] {
                let Ok(設定檔們) = std::fs::read_dir(文件夾.join(遊戲.name()).join(類別)) else { continue };
                for 設定檔 in 設定檔們.flatten() {
                    let 設定路徑 = 設定檔.path().join("config_local.cfg");
                    let Ok(寫入時刻) = std::fs::metadata(&設定路徑).and_then(|資料| 資料.modified()) else { continue };
                    if 最新.as_ref().is_none_or(|(時刻, _)| 寫入時刻 > *時刻) {
                        最新 = Some((寫入時刻, 設定路徑));
                    }
                }
            }
        }
    }
    最新.map(|(_, 路徑)| 路徑)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 從設定檔讀出方向盤鏡頭設定() {
        let 設定文字 =
            "uset g_cam_steering_reverse \"1\"\nuset g_cam_steering_value \"0.5\"\nuset g_cam_steering \"1\"\n";
        let 設定 = CameraSettings::從文字讀取(設定文字);
        assert_eq!(設定, CameraSettings { steering: true, steering_multiplier: 0.5 });
        // 左打滿（逆時針）：全幅轉動的一半，向左。
        assert!((設定.steering_turn(1.0) - STEERING_LOOK_DEGREES / 2.0 / 360.0).abs() < 1e-6);
        assert!(設定.steering_turn(-1.0) < 0.0);
        // 關閉時不轉動。
        assert_eq!(CameraSettings::從文字讀取("uset g_cam_steering \"0\"").steering_turn(1.0), 0.0);
        // 未提及時用遊戲預設值。
        assert_eq!(CameraSettings::從文字讀取(""), CameraSettings::default());
        assert_eq!(CameraSettings::從文字讀取("uset g_cam_steering_value \"nan\"").steering_multiplier, 1.0);
    }

    #[test]
    fn 倍率夾限與異常值() {
        assert_eq!(CameraSettings::從文字讀取("uset g_cam_steering_value \"9\"").steering_multiplier, 4.0);
        assert_eq!(CameraSettings::從文字讀取("uset g_cam_steering_value \"-2\"").steering_multiplier, 0.0);
        assert_eq!(CameraSettings::從文字讀取("uset g_cam_steering_value \"inf\"").steering_multiplier, 1.0);
        assert_eq!(CameraSettings::default().steering_turn(f32::NAN), 0.0);
        assert_eq!(CameraSettings::default().steering_turn(2.0), CameraSettings::default().steering_turn(1.0));
    }
}
