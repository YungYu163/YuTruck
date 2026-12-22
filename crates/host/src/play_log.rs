//! 網頁播放器的播放行為日誌（2026-10-21：玩家的 Spotify 會跳歌、
//! 播放十秒後無聲，YouTube 則從未成功播放，而日誌毫無記載）：
//! 記錄行為的每次變化（載入中、播放中、已暫停、已停止、換到下一首），
//! 以及停在曲目的哪個位置。從不記錄播放內容：
//! 曲目只作比對，永不寫入日誌。

/// 播放器目前的行為，依其播放回報判定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    Loading,
    Playing,
    Paused,
}

/// 由回報中的載入與播放旗標判定播放器行為；載入優先於播放。
pub fn doing(loading: bool, playing: bool) -> Doing {
    match (loading, playing) {
        (true, _) => Doing::Loading,
        (false, true) => Doing::Playing,
        (false, false) => Doing::Paused,
    }
}

/// 一次播放回報中日誌需要的部分：行為、曲目（只比對、不記錄），
/// 以及曲目內的播放位置（秒）。
pub struct Heard<'a> {
    pub doing: Doing,
    pub track: Option<&'a str>,
    pub position: f64,
}

/// 單一播放器的行為日誌：上次的行為、當時的曲目與位置。
pub struct PlayLog {
    名稱: &'static str,
    上次: Option<(Doing, Option<String>, f64)>,
}

impl PlayLog {
    pub fn new(name: &'static str) -> Self {
        Self { 名稱: name, 上次: None }
    }

    /// 處理一次播放回報（`None` 表示無可播放、已停止）；
    /// 行為有變化時回傳要寫入日誌的一行，否則回傳 `None`。
    pub fn heard(&mut self, now: Option<Heard>) -> Option<String> {
        let 行 = self.變化行(now.as_ref());
        self.上次 = now.map(|回報| (回報.doing, 回報.track.map(str::to_owned), 回報.position));
        行
    }

    /// 依上次狀態與本次回報，決定要記錄的一行（不更新狀態）。
    fn 變化行(&self, 現在: Option<&Heard>) -> Option<String> {
        let 名稱 = self.名稱;
        match (&self.上次, 現在) {
            (None, None) => None,
            (Some((_, _, 位置)), None) => Some(format!("[{名稱}] stopped at {位置:.0} s")),
            (上次, Some(現在)) => {
                if 換了曲目(上次.as_ref(), 現在) {
                    return Some(換曲行(名稱, 現在.doing));
                }
                let 上次行為 = 上次.as_ref().map(|(行為, _, _)| *行為);
                if 上次行為 == Some(現在.doing) {
                    return None;
                }
                Some(行為行(名稱, 現在.doing, 現在.position))
            }
        }
    }
}

/// 是否換到另一首曲目：先前有回報、本次有曲目、且與先前曲目不同。
fn 換了曲目(上次: Option<&(Doing, Option<String>, f64)>, 現在: &Heard) -> bool {
    let 同一首 = 上次.is_some_and(|(_, 曲目, _)| 曲目.as_deref() == 現在.track);
    !同一首 && 上次.is_some() && 現在.track.is_some()
}

/// 換曲時的一行，依換曲後的行為區分。
fn 換曲行(名稱: &str, 行為: Doing) -> String {
    match 行為 {
        Doing::Playing => format!("[{名稱}] next track, playing"),
        Doing::Loading => format!("[{名稱}] next track, loading"),
        Doing::Paused => format!("[{名稱}] next track, paused"),
    }
}

/// 行為變化時的一行，附目前位置（秒，取整顯示）。
fn 行為行(名稱: &str, 行為: Doing, 位置: f64) -> String {
    match 行為 {
        Doing::Playing => format!("[{名稱}] playing at {位置:.0} s"),
        Doing::Loading => format!("[{名稱}] loading at {位置:.0} s"),
        Doing::Paused => format!("[{名稱}] paused at {位置:.0} s"),
    }
}

/// 曲目載入多久後，日誌要說明它為何尚未開始播放。
pub const STUCK_AFTER: std::time::Duration = std::time::Duration::from_secs(20);

/// 播放器曲目載入過久的追蹤（2026-10-27：玩家的 YouTube 影片停在載入中，
/// 日誌卻只寫載入中）：記錄開始載入的時刻，以及是否已在日誌中說明。
#[derive(Default)]
pub struct Stuck {
    載入中: Option<(String, std::time::Instant)>,
    已說明: bool,
}

impl Stuck {
    /// 處理 `track` 的一次回報（載入中或否，時刻為 `now`）：
    /// 日誌現在是否應說明它為何尚未開始（每次載入只說明一次；
    /// 播放過或換另一首載入後才重新計算）。
    pub fn heard(&mut self, track: Option<&str>, loading: bool, now: std::time::Instant) -> bool {
        let Some(曲目) = track.filter(|_| loading) else {
            *self = Self::default();
            return false;
        };
        if !matches!(&self.載入中, Some((先前, _)) if 先前 == 曲目) {
            *self = Self { 載入中: Some((曲目.to_owned(), now)), 已說明: false };
        }
        let 已過久 = self
            .載入中
            .as_ref()
            .is_some_and(|(_, 開始)| now.duration_since(*開始) >= STUCK_AFTER);
        if 已過久 && !self.已說明 {
            self.已說明 = true;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 載入過久只說明一次() {
        let 起點 = std::time::Instant::now();
        let 時刻 = |秒數: u64| 起點 + std::time::Duration::from_secs(秒數);
        let mut 卡住 = Stuck::default();
        assert!(!卡住.heard(Some("a"), true, 時刻(0)));
        assert!(!卡住.heard(Some("a"), true, 時刻(15)));
        assert!(卡住.heard(Some("a"), true, 時刻(20)));
        // 同一次載入只說明一次。
        assert!(!卡住.heard(Some("a"), true, 時刻(40)));
        // 播放後再次載入：重新計算。
        assert!(!卡住.heard(Some("a"), false, 時刻(41)));
        assert!(!卡住.heard(Some("a"), true, 時刻(42)));
        assert!(卡住.heard(Some("a"), true, 時刻(62)));
        // 換另一首載入：各自計算。
        assert!(!卡住.heard(Some("b"), true, 時刻(63)));
        assert!(卡住.heard(Some("b"), true, 時刻(83)));
        // 無可播放時無需說明。
        assert!(!卡住.heard(None, true, 時刻(200)));
    }

    fn 回報(行為: Doing, 曲目: &str, 位置: f64) -> Option<Heard<'_>> {
        Some(Heard { doing: 行為, track: Some(曲目), position: 位置 })
    }

    #[test]
    fn 記錄行為每次變化但不記錄內容() {
        let mut 日誌 = PlayLog::new("spotify");
        assert_eq!(日誌.heard(回報(Doing::Loading, "a", 0.0)).as_deref(), Some("[spotify] loading at 0 s"));
        assert_eq!(日誌.heard(回報(Doing::Playing, "a", 0.2)).as_deref(), Some("[spotify] playing at 0 s"));
        // 繼續播放時不記錄。
        assert_eq!(日誌.heard(回報(Doing::Playing, "a", 5.0)), None);
        assert_eq!(日誌.heard(回報(Doing::Paused, "a", 10.4)).as_deref(), Some("[spotify] paused at 10 s"));
        // 換曲時只說換了，不說換成哪首。
        assert_eq!(日誌.heard(回報(Doing::Playing, "b", 0.0)).as_deref(), Some("[spotify] next track, playing"));
        assert_eq!(日誌.heard(None).as_deref(), Some("[spotify] stopped at 0 s"));
        assert_eq!(日誌.heard(None), None);
    }

    #[test]
    fn 曲目無聲停止時顯示位置() {
        let mut 日誌 = PlayLog::new("spotify");
        日誌.heard(回報(Doing::Playing, "a", 0.0));
        日誌.heard(回報(Doing::Playing, "a", 10.2));
        assert_eq!(日誌.heard(None).as_deref(), Some("[spotify] stopped at 10 s"));
    }

    #[test]
    fn 首次回報無曲目時記錄行為() {
        let mut 日誌 = PlayLog::new("youtube");
        let 無曲目 = Heard { doing: Doing::Paused, track: None, position: 0.0 };
        assert_eq!(日誌.heard(Some(無曲目)).as_deref(), Some("[youtube] paused at 0 s"));
    }
}
