//! Spotify 後端：以獨立 WebView 在駕駛室頁面之下隱藏運行官方網頁播放器，
//! 駕駛室看到的是自家 Spotify 應用介面，實際播放與查詢由頁面以自身工作階段完成。
//!
//! 登入走官方頁面，開在桌面視窗並共用此 WebView 的設定檔；登出只清除此設定檔的
//! cookie。帳戶資料不經主機轉手：頁面工作階段留在頁面內，傳出的只有應用顯示的
//! 名稱、封面、播放狀態與登入與否，多餘欄位在此丟棄，不保存亦不記錄。
//!
//! 聲音經貨車喇叭輸出，與 Apple Music 相同做法：頁面獲告知喇叭位置、駕駛頭部
//! 與車外鏡頭距離，受保護的音訊仍經頁面自身音效處理後在駕駛室播放。

use std::cell::RefCell;
use std::path::Path;

use crate::signin::{self, Confirming, Progress, SignInWindow};
use crate::speakers::{self, Equalizer, Head, Speaker};
use crate::webview::{self, OffscreenWebView, Stage};

/// Spotify 網頁播放器首頁。
pub const HOME: &str = "https://open.spotify.com/";

#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "action", rename_all = "camelCase", rename_all_fields = "camelCase")]
/// 駕駛室頁面向 Spotify 發出的指令。
pub enum Command {
    Start,
    SignIn,
    SignUp,
    SignOut,
    Ask {
        id: u32,
        question: Question,
    },
    Play {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<String>,
    },
    Pause,
    Next,
    Previous,
    Seek {
        seconds: f64,
    },
    Volume {
        percent: f64,
    },
    Fade {
        level: f64,
    },
    Shuffle {
        on: bool,
    },
    Repeat {
        mode: Repeat,
    },
    Save {
        uri: String,
        on: bool,
    },
}

impl Command {
    fn goes_to_page(&self) -> bool {
        !matches!(self, Command::Start | Command::SignIn | Command::SignUp | Command::SignOut)
    }
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "ask", rename_all = "camelCase", rename_all_fields = "camelCase")]
/// 應用向 Spotify 提出的查詢種類。
pub enum Question {
    Home {
        #[serde(default)]
        facet: String,
        #[serde(default)]
        signed_in: bool,
    },
    Library,
    Browse,
    Search {
        query: String,
    },
    Collection {
        uri: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<String>,
    },
    Artist {
        uri: String,
    },
    Lyrics {
        uri: String,
    },
}

/// 純數字字串檢查：分頁偏移與曲目編號共用，長度由呼叫端把關。
fn all_ascii_digits(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_digit())
}

/// 分頁續取位置只接受 1 至 6 位的十進位偏移，避免頁面任意字串直達查詢。
fn offset_shape_ok(more: &str) -> bool {
    (1..=6).contains(&more.len()) && all_ascii_digits(more)
}

/// 歌詞查詢只接受正規曲目 URI：固定前綴加 22 字元英數字編號。
fn track_uri_ok(uri: &str) -> bool {
    match uri.strip_prefix("spotify:track:") {
        Some(id) => id.len() == 22 && id.bytes().all(|byte| byte.is_ascii_alphanumeric()),
        None => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
/// 重複播放模式。
pub enum Repeat {
    Off,
    All,
    One,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
/// 條目種類：歌單、專輯、藝人、節目、已按讚歌曲或單曲。
pub enum Kind {
    Playlist,
    Album,
    Artist,
    Show,
    Liked,
    Track,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
/// 一列、一張卡或捷徑：種類、名稱、出處、封面與封面色。
pub struct Item {
    pub uri: String,
    pub kind: Kind,
    pub name: String,
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub songs: Option<u32>,
    #[serde(default)]
    pub image: Option<String>,
    pub color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
/// 具名參照：URI 與顯示名稱。
pub struct Named {
    pub uri: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
/// 一首歌：名稱、藝人、專輯、封面、長度、是否露骨與是否已收藏。
pub struct Track {
    pub uri: String,
    pub name: String,
    #[serde(default)]
    pub artists: Vec<Named>,
    pub album: Named,
    #[serde(default)]
    pub image: Option<String>,
    pub color: String,
    pub duration: f64,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
/// 歌單或專輯頁面，含續取位置。
pub struct Collection {
    pub item: Item,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
/// 藝人頁面：熱門歌曲與發行作品。
pub struct ArtistPage {
    pub item: Item,
    #[serde(default)]
    pub listeners: u64,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub popular: Vec<Track>,
    #[serde(default)]
    pub releases: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
/// 首頁分類標籤。
pub struct Chip {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
/// 首頁一排貨架。
pub struct Section {
    pub title: String,
    pub items: Vec<Item>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recent: bool,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
/// 首頁內容：標籤、捷徑與貨架。
pub struct Home {
    #[serde(default)]
    pub chips: Vec<Chip>,
    #[serde(default)]
    pub shortcuts: Vec<Item>,
    #[serde(default)]
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
/// 瀏覽分類磚：名稱、顏色與角落封面。
pub struct Category {
    pub name: String,
    pub color: String,
    #[serde(default)]
    pub cover: Option<Item>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
/// 搜尋結果分組。
pub struct Results {
    #[serde(default)]
    pub top: Option<Item>,
    #[serde(default)]
    pub top_track: Option<Track>,
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub artists: Vec<Item>,
    #[serde(default)]
    pub playlists: Vec<Item>,
    #[serde(default)]
    pub albums: Vec<Item>,
}

#[derive(Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
/// 查詢回覆，以編號對應原提問；失敗時只標記失敗。
pub struct Answer {
    #[serde(rename(serialize = "id"))]
    pub answer: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<Home>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<Vec<Item>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browse: Option<Vec<Category>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<Results>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<Collection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<ArtistPage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<crate::lyrics::Lyrics>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
/// 現正播放的出處。
pub struct Context {
    pub uri: String,
    #[serde(default)]
    pub name: String,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
/// 現正播放狀態：歌曲、出處、進度、選項與接續歌曲。
pub struct Playback {
    #[serde(default)]
    pub track: Option<Track>,
    #[serde(default)]
    pub context: Option<Context>,
    pub playing: bool,
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub shuffle: bool,
    pub repeat: Repeat,
    #[serde(default)]
    pub volume: Option<f64>,
    #[serde(default)]
    pub here: Option<bool>,
    #[serde(default)]
    pub next: Vec<Track>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
/// 頁面登入與播放狀態。
pub struct State {
    pub signed_in: bool,
    pub playing: bool,
}

#[derive(Debug, PartialEq)]
/// 後端向外通報的事件。
pub enum Report {
    Spectrum(Vec<u8>),
    State(State),
    SignInWindow(bool),
    Confirming(bool),
    Answer(Box<Answer>),
    Playback(Option<Box<Playback>>),
    Timing(Timing),
}

#[derive(Clone, Debug, PartialEq)]
/// 一次播放動作的出聲耗時與步驟，只含時間與種類。
pub struct Timing {
    pub action: &'static str,
    pub sounding: Option<u64>,
    pub steps: String,
}

/// 播放步驟只保留種類字母、時間數字與少數分隔符號，上限 2400 字元，
/// 頁面其餘內容不入日誌。
fn sanitise_steps(said: &str) -> String {
    let mut kept = String::new();
    let mut kept_count = 0usize;
    for ch in said.chars() {
        if kept_count >= 2400 {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, ' ' | ',' | '>' | '!' | ':') {
            kept.push(ch);
            kept_count += 1;
        }
    }
    kept
}

const SLOW_LOG_MS: u64 = 1500;

impl Timing {
    /// 日誌用的一行計時摘要。
    pub fn line(&self) -> String {
        let sound = self.sound_phrase();
        let steps = self.steps_suffix();
        format!("[spotify] {}: {sound}{steps}", self.action)
    }

    /// 出聲耗時的一句話；20 秒內未出聲則明說未出聲。
    fn sound_phrase(&self) -> String {
        match self.sounding {
            Some(ms) => format!("sound in {ms} ms"),
            None => "no sound in 20 s".to_string(),
        }
    }

    /// 只有慢播（或未出聲）才附上步驟，方便追蹤時間花在哪一步。
    fn steps_suffix(&self) -> String {
        let slow = self.sounding.is_none_or(|ms| ms > SLOW_LOG_MS);
        if slow && !self.steps.is_empty() {
            format!(" (steps: {})", self.steps)
        } else {
            String::new()
        }
    }
}

/// Spotify 後端本體：隱藏 WebView、登入視窗與待通報佇列。
pub struct Spotify {
    page_view: OffscreenWebView,
    sign_window: RefCell<Option<SignInWindow>>,
    confirm_wait: Confirming,
    queued: RefCell<Vec<Report>>,
    last_told: RefCell<LastTold>,
}

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(tag = "action", rename_all = "camelCase")]
/// 主機告知頁面的駕駛室狀態，駕駛室頁面不可代發。
enum CabNotice {
    Speakers {
        speakers: Option<Vec<Speaker>>,
    },
    Head {
        #[serde(flatten)]
        head: Head,
    },
    Outside {
        on: bool,
        distance: f32,
    },
    Equalizer {
        #[serde(flatten)]
        equalizer: Equalizer,
    },
    Spectrum {
        on: bool,
    },
}

#[derive(Debug, Default)]
/// 上次告知頁面的駕駛室狀態與原樣訊息，供頁面重載後重送。
struct LastTold {
    sent_speakers: Option<Option<Vec<Speaker>>>,
    sent_head: Option<Head>,
    sent_camera: Option<(bool, f32)>,
    sent_equalizer: Option<Equalizer>,
    sent_spectrum: Option<bool>,
    wire: [Option<String>; 5],
}

/// 提問形狀攔截：歌詞只問正規曲目、續取只用數字偏移，不合規者靜默丟棄，
/// 不轉交頁面，也不回錯誤給駕駛室。
fn ask_shape_rejected(command: &Command) -> bool {
    match command {
        Command::Ask { question: Question::Lyrics { uri }, .. } => !track_uri_ok(uri),
        Command::Ask { question: Question::Collection { more: Some(more), .. }, .. } => !offset_shape_ok(more),
        _ => false,
    }
}

impl Spotify {
    /// 底層 WebView，供效能統計計算其程序。
    pub fn view(&self) -> &OffscreenWebView {
        &self.page_view
    }

    /// 在舞台框架內開啟隱藏的網頁播放器；啟動次序固定，勿調換。
    pub fn start(stage: &Stage, width: u32, height: u32, user_data: &Path) -> Result<Self, webview::Error> {
        let view = OffscreenWebView::new(stage, width, height, user_data)?;
        view.log_as("spotify")?;
        view.show(false)?;
        stage.add(&view, false)?;
        // 啟動腳本次序固定：先貨車喇叭音效，後 Spotify 頁面腳本。
        view.add_startup_script(concat!(include_str!("cab_sound.js"), "\n", include_str!("spotify.js")))?;
        view.navigate(HOME)?;
        Ok(Self {
            page_view: view,
            sign_window: RefCell::new(None),
            confirm_wait: Confirming::default(),
            queued: RefCell::new(Vec::new()),
            last_told: RefCell::default(),
        })
    }

    /// 處理一則駕駛室指令。
    pub fn command(&self, command: &Command) -> windows::core::Result<()> {
        // 主機自家指令就地處理；其餘先過形狀檢查，再原樣轉交頁面。
        match command {
            Command::Start => Ok(()),
            Command::SignIn => {
                self.show_sign_in(&signin::SPOTIFY);
                Ok(())
            }
            Command::SignUp => {
                self.show_sign_in(&signin::SPOTIFY_SIGN_UP);
                Ok(())
            }
            Command::SignOut => {
                self.page_view.delete_cookies()?;
                self.page_view.navigate(HOME)
            }
            _ if ask_shape_rejected(command) => Ok(()),
            _ if command.goes_to_page() => {
                self.page_view.post_json(&serde_json::to_string(command).unwrap_or_default())
            }
            _ => Ok(()),
        }
    }

    /// 開啟登入或註冊視窗；已開啟則帶到前景。
    fn show_sign_in(&self, site: &'static signin::Site) {
        let mut slot = self.sign_window.borrow_mut();
        if let Some(window) = slot.as_ref() {
            window.bring_forward();
            return;
        }
        match SignInWindow::open(self.page_view.environment(), site) {
            Ok(window) => {
                *slot = Some(window);
                self.queued.borrow_mut().push(Report::SignInWindow(true));
            }
            Err(e) => crate::startup::mark(&format!("host: the Spotify sign-in window couldn't open: {e}")),
        }
    }

    /// 組裝一則駕駛室通知：先存入重送槽位，再送往頁面；
    /// 頁面重新載入時按槽位原樣重送，不重新計算。
    fn post_notice(
        &self,
        last: &mut LastTold,
        slot: usize,
        notice: &CabNotice,
    ) -> windows::core::Result<()> {
        let wire = serde_json::to_string(notice).unwrap_or_default();
        last.wire[slot] = Some(wire.clone());
        self.page_view.post_json(&wire)
    }

    /// 把喇叭、頭部、鏡頭、音調與頻譜需求告知頁面，只送有變化的項目。
    pub fn cab(
        &self,
        speakers: Option<&[Speaker]>,
        head: Head,
        outside: bool,
        distance: f32,
        equalizer: Equalizer,
        spectrum: bool,
    ) -> windows::core::Result<()> {
        let mut last = self.last_told.borrow_mut();
        if last.sent_head != Some(head) && head.is_sound() {
            last.sent_head = Some(head);
            self.post_notice(&mut last, 1, &CabNotice::Head { head })?;
        }
        if last.sent_speakers.as_ref().map(Option::as_deref) != Some(speakers) {
            let speakers = speakers.map(<[_]>::to_vec);
            last.sent_speakers = Some(speakers.clone());
            self.post_notice(&mut last, 0, &CabNotice::Speakers { speakers })?;
        }
        let camera = (outside, if outside { (distance * 4.0).round() / 4.0 } else { 0.0 });
        if last.sent_camera != Some(camera) && camera.1.is_finite() {
            last.sent_camera = Some(camera);
            self.post_notice(&mut last, 2, &CabNotice::Outside { on: camera.0, distance: camera.1 })?;
        }
        if last.sent_equalizer != Some(equalizer) {
            last.sent_equalizer = Some(equalizer);
            self.post_notice(&mut last, 3, &CabNotice::Equalizer { equalizer })?;
        }
        if last.sent_spectrum != Some(spectrum) {
            last.sent_spectrum = Some(spectrum);
            self.post_notice(&mut last, 4, &CabNotice::Spectrum { on: spectrum })?;
        }
        Ok(())
    }

    /// 取走自上次呼叫以來的全部報告。
    pub fn take_reports(&self) -> Vec<Report> {
        let mut reports = std::mem::take(&mut *self.queued.borrow_mut());
        self.poll_sign_window(&mut reports);
        for message in self.page_view.take_page_messages() {
            self.dispatch_page_message(&message, &mut reports);
        }
        // 分派期間新排隊的報告（例如頁面要求登入）接在頁面報告之後。
        reports.extend(self.queued.borrow_mut().drain(..));
        let signed_in = latest_signed_in(&reports);
        if self.confirm_wait.ended(signed_in) {
            reports.push(Report::Confirming(false));
        }
        reports
    }

    /// 登入視窗收尾：關閉即通報；登入成功則頁面重載並開始等候確認。
    fn poll_sign_window(&self, reports: &mut Vec<Report>) {
        let progress = self.sign_window.borrow().as_ref().map(SignInWindow::progress);
        if let Some(progress @ (Progress::SignedIn | Progress::Closed)) = progress {
            self.sign_window.borrow_mut().take();
            reports.push(Report::SignInWindow(false));
            if progress == Progress::SignedIn {
                let _ = self.page_view.navigate(HOME);
                self.confirm_wait.start();
                reports.push(Report::Confirming(true));
            }
        }
    }

    /// 頁面一則訊息的分派：頻譜先行，其餘按解碼結果轉成報告或動作。
    fn dispatch_page_message(&self, message: &str, reports: &mut Vec<Report>) {
        if let Some(bars) = speakers::read_spectrum(message) {
            reports.push(Report::Spectrum(bars));
            return;
        }
        match decode_page_message(message) {
            Some(PageSaid::AskSignIn) => self.show_sign_in(&signin::SPOTIFY),
            Some(PageSaid::Loaded) => self.resend_cab_notices(),
            Some(PageSaid::SpeakerNote(said)) => log!("[spotify] speakers: {said}"),
            Some(PageSaid::NowState(state)) => reports.push(Report::State(state)),
            Some(PageSaid::Reply(answer)) => reports.push(Report::Answer(answer)),
            Some(PageSaid::NowPlaying(playback)) => reports.push(Report::Playback(playback)),
            Some(PageSaid::PlayTiming(timing)) => reports.push(Report::Timing(timing)),
            None => {}
        }
    }

    /// 頁面重新載入後，把先前五則駕駛室通知按槽位原樣重送。
    fn resend_cab_notices(&self) {
        for wire in self.last_told.borrow().wire.iter().flatten() {
            let _ = self.page_view.post_json(wire);
        }
    }

    /// WebView 自上次呼叫以來是否失敗。
    pub fn failed(&self) -> bool {
        self.page_view.take_failure().is_some()
    }

    /// 把 WebView 移離舞台，隨本體丟棄而關閉。
    pub fn close(self, stage: &Stage) {
        let _ = stage.remove(&self.page_view);
    }
}

/// 報告中最新一則登入狀態；沒有狀態報告時為 None，交確認邏輯判斷逾時。
fn latest_signed_in(reports: &[Report]) -> Option<bool> {
    reports.iter().rev().find_map(|report| match report {
        Report::State(state) => Some(state.signed_in),
        _ => None,
    })
}

/// 頁面傳回訊息的解碼結果。
enum PageSaid {
    AskSignIn,
    Loaded,
    SpeakerNote(String),
    NowState(State),
    Reply(Box<Answer>),
    NowPlaying(Option<Box<Playback>>),
    PlayTiming(Timing),
}

/// 解碼頁面一則訊息；不認得的內容回傳 None。
fn decode_page_message(message: &str) -> Option<PageSaid> {
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    // 旗標類訊息優先：要求登入、頁面載入完成。
    if flag_is_true(&value, "signIn") {
        return Some(PageSaid::AskSignIn);
    }
    if flag_is_true(&value, "ready") {
        return Some(PageSaid::Loaded);
    }
    if value.get("speakers").and_then(serde_json::Value::as_str).is_some() {
        return speaker_note(&value);
    }
    if value.get("answer").is_some() {
        return decode_reply(&value);
    }
    if let Some(timing) = value.get("timing") {
        return Some(decode_timing(timing));
    }
    if let Some(playback) = value.get("playback") {
        return decode_now_playing(playback);
    }
    serde_json::from_value::<State>(value).ok().map(PageSaid::NowState)
}

/// 頁面旗標欄位是否明確為 true；缺欄位或型別不符一律視作否。
fn flag_is_true(value: &serde_json::Value, key: &str) -> bool {
    value.get(key).and_then(serde_json::Value::as_bool) == Some(true)
}

/// 喇叭狀態自述只放行頁面既有的三種說法且長度受限，
/// 其餘頁面內容不入日誌。
fn speaker_note(value: &serde_json::Value) -> Option<PageSaid> {
    let said = value.get("speakers").and_then(serde_json::Value::as_str)?;
    let known = said == "no media element found"
        || said.starts_with("through the speakers (")
        || said.starts_with("silent while playing (");
    (known && said.len() <= 60).then(|| PageSaid::SpeakerNote(said.to_owned()))
}

/// 提問回覆解碼：只保留應用顯示的欄位，歌詞再經檢查；
/// 解不出來時以同一編號回報失敗，免應用一直等候。
fn decode_reply(value: &serde_json::Value) -> Option<PageSaid> {
    match serde_json::from_value::<Answer>(value.clone()) {
        Ok(mut answer) => {
            answer.lyrics = answer.lyrics.map(crate::lyrics::Lyrics::checked);
            Some(PageSaid::Reply(Box::new(answer)))
        }
        Err(_) => {
            let id = value.get("answer").and_then(serde_json::Value::as_u64)?;
            Some(PageSaid::Reply(Box::new(Answer {
                answer: u32::try_from(id).ok()?,
                failed: true,
                ..Default::default()
            })))
        }
    }
}

/// 播放計時解碼：動作只認三種既有名稱，其餘歸作一般播放；
/// 步驟字串經清洗後才保留。
fn decode_timing(timing: &serde_json::Value) -> PageSaid {
    let action = match timing.get("action").and_then(serde_json::Value::as_str) {
        Some("resume") => "resume",
        Some("next") => "next",
        Some("previous") => "previous",
        _ => "play",
    };
    PageSaid::PlayTiming(Timing {
        action,
        sounding: timing.get("sounding").and_then(serde_json::Value::as_u64),
        steps: sanitise_steps(timing.get("steps").and_then(serde_json::Value::as_str).unwrap_or("")),
    })
}

/// 現正播放解碼：null 代表無播放；解不出的內容直接丟棄。
fn decode_now_playing(playback: &serde_json::Value) -> Option<PageSaid> {
    if playback.is_null() {
        return Some(PageSaid::NowPlaying(None));
    }
    serde_json::from_value::<Playback>(playback.clone())
        .ok()
        .map(|parsed| PageSaid::NowPlaying(Some(Box::new(parsed))))
}

/// 組裝駕駛室用的登入與播放狀態訊息；未運行時欄位為 null。
pub fn state_message(state: Option<&State>, signing_in: bool) -> String {
    serde_json::json!({
        "type": "spotify",
        "signedIn": state.map(|s| s.signed_in),
        "playing": state.map(|s| s.playing),
        "signingIn": signing_in,
    })
    .to_string()
}

/// 組裝駕駛室用的查詢回覆訊息。
pub fn answer_message(answer: &Answer) -> String {
    let mut message = serde_json::to_value(answer).unwrap_or_default();
    message["type"] = "spotifyAnswer".into();
    message.to_string()
}

/// 組裝駕駛室用的現正播放訊息；無播放時為 null。
pub fn playback_message(playback: Option<&Playback>) -> String {
    serde_json::json!({ "type": "spotifyPlayback", "playback": playback }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_cabin_pages_commands() {
        let ask: Command =
            serde_json::from_str(r#"{"action":"ask","id":3,"question":{"ask":"home","facet":"","signedIn":true}}"#)
                .unwrap();
        assert_eq!(ask, Command::Ask { id: 3, question: Question::Home { facet: String::new(), signed_in: true } });
        let play: Command =
            serde_json::from_str(r#"{"action":"play","context":"spotify:album:1","track":"spotify:track:2"}"#).unwrap();
        assert_eq!(
            play,
            Command::Play { context: Some("spotify:album:1".into()), track: Some("spotify:track:2".into()) }
        );
        assert_eq!(
            serde_json::from_str::<Command>(r#"{"action":"play"}"#).unwrap(),
            Command::Play { context: None, track: None }
        );
        assert_eq!(
            serde_json::from_str::<Command>(r#"{"action":"repeat","mode":"one"}"#).unwrap(),
            Command::Repeat { mode: Repeat::One }
        );
        assert_eq!(serde_json::from_str::<Command>(r#"{"action":"signUp"}"#).unwrap(), Command::SignUp);
        assert_eq!(
            serde_json::from_str::<Command>(r#"{"action":"volume","percent":40}"#).unwrap(),
            Command::Volume { percent: 40.0 }
        );
        assert_eq!(serde_json::from_str::<Command>(r#"{"action":"start"}"#).unwrap(), Command::Start);
        assert!(serde_json::from_str::<Command>(r#"{"action":"explode"}"#).is_err());
    }

    #[test]
    fn passes_the_page_its_commands_as_the_app_sent_them() {
        assert!(track_uri_ok("spotify:track:4cOdK2wGLETKBW3PvgPWqT"));
        assert!(
            !track_uri_ok("spotify:track:4cOdK2wGLETKBW3PvgPWqT/../x") && !track_uri_ok("spotify:album:4cOdK2wGLETKBW3PvgPWqT")
        );
        let ask = Command::Ask { id: 9, question: Question::Search { query: "tarkan".into() } };
        assert_eq!(
            serde_json::to_string(&ask).unwrap(),
            r#"{"action":"ask","id":9,"question":{"ask":"search","query":"tarkan"}}"#
        );
        assert_eq!(
            serde_json::to_string(&Command::Play { context: None, track: None }).unwrap(),
            r#"{"action":"play"}"#
        );
        assert!(ask.goes_to_page() && !Command::SignOut.goes_to_page() && !Command::Start.goes_to_page());
    }

    #[test]
    fn reads_spotifys_page() {
        assert_eq!(decode_page_message(r#"{"signIn":true}"#), Some(PageSaid::AskSignIn));
        assert_eq!(
            decode_page_message(r#"{"signedIn":true,"playing":false}"#),
            Some(PageSaid::NowState(State { signed_in: true, playing: false }))
        );
        assert_eq!(decode_page_message(r#"{"playback":null}"#), Some(PageSaid::NowPlaying(None)));
        assert_eq!(decode_page_message(r#"{"ready":true}"#), Some(PageSaid::Loaded));
        let Some(PageSaid::PlayTiming(timing)) = decode_page_message(
            r#"{"timing":{"action":"resume","sounding":2400,"steps":"button 2, session:playing 30, <b>https://x 9"}}"#,
        ) else {
            panic!("not a timing")
        };
        assert_eq!(
            timing.line(),
            "[spotify] resume: sound in 2400 ms (steps: button 2, session:playing 30, b>https:x 9)"
        );
        let Some(PageSaid::PlayTiming(quick)) =
            decode_page_message(r#"{"timing":{"action":"next","sounding":300,"steps":"command> 1, command 200"}}"#)
        else {
            panic!("not a timing")
        };
        assert_eq!(quick.line(), "[spotify] next: sound in 300 ms");
        let Some(PageSaid::PlayTiming(silent)) = decode_page_message(r#"{"timing":{"action":"play","sounding":null,"steps":""}}"#)
        else {
            panic!("not a timing")
        };
        assert_eq!(silent.line(), "[spotify] play: no sound in 20 s");
        assert_eq!(serde_json::to_string(&Command::Fade { level: 0.5 }).unwrap(), r#"{"action":"fade","level":0.5}"#);
        assert_eq!(
            decode_page_message(r#"{"speakers":"through the speakers (video)"}"#),
            Some(PageSaid::SpeakerNote("through the speakers (video)".into()))
        );
        assert_eq!(
            decode_page_message(r#"{"speakers":"silent while playing (2 elements, taken one paused)"}"#),
            Some(PageSaid::SpeakerNote("silent while playing (2 elements, taken one paused)".into()))
        );
        assert_eq!(decode_page_message(r#"{"speakers":"anything else"}"#), None);
        assert_eq!(decode_page_message("not json"), None);
    }

    #[test]
    fn passes_on_only_what_the_app_shows() {
        let page = r##"{"answer":4,"library":[{"uri":"spotify:collection:tracks","kind":"liked","name":"Liked Songs",
            "songs":128,"image":null,"color":"#5038a0","pinned":true,"owner":{"username":"someone"}}],
            "account":"someone@example.com"}"##;
        let Some(PageSaid::Reply(answer)) = decode_page_message(page) else { panic!("not an answer") };
        assert_eq!(
            answer_message(&answer),
            r##"{"id":4,"library":[{"by":"","color":"#5038a0","description":"","image":null,"kind":"liked","name":"Liked Songs","pinned":true,"songs":128,"uri":"spotify:collection:tracks"}],"type":"spotifyAnswer"}"##
        );
    }

    #[test]
    fn says_when_an_answer_doesnt_read() {
        let Some(PageSaid::Reply(answer)) = decode_page_message(r#"{"answer":5,"home":{"sections":"not a list"}}"#) else {
            panic!("not an answer")
        };
        assert_eq!(answer_message(&answer), r#"{"failed":true,"id":5,"type":"spotifyAnswer"}"#);
    }

    #[test]
    fn passes_on_what_plays() {
        let page = r##"{"playback":{"track":{"uri":"spotify:track:1","name":"Şımarık","artists":[{"uri":"spotify:artist:2","name":"Tarkan"}],
            "album":{"uri":"spotify:album:3","name":"Ölürüm Sana"},"image":null,"color":"#C01818","duration":240.5,"explicit":false,
            "saved":true},"context":{"uri":"spotify:album:3","name":"Ölürüm Sana","kind":"album"},"playing":true,"position":12.5,
            "duration":240.5,"shuffle":false,"repeat":"all","volume":0.5,"next":[],"devices":[{"name":"Someone's phone"}]}}"##;
        let Some(PageSaid::NowPlaying(Some(playback))) = decode_page_message(page) else { panic!("not a playback") };
        assert_eq!(playback.repeat, Repeat::All);
        let message = playback_message(Some(&playback));
        assert!(message.contains(r#""name":"Şımarık""#) && message.contains(r#""saved":true"#));
        assert!(message.contains(r#""volume":0.5"#), "the volume passes: {message}");
        assert!(!message.contains("phone"), "devices never pass: {message}");
    }

    #[test]
    #[ignore = "asks open.spotify.com"]
    fn answers_a_songs_words() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全：COM 只在此測試自身執行緒初始化一次，先於一切使用。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data =
            std::path::PathBuf::from(std::env::var_os("WESTPLAY_SPOTIFY_PROFILE").expect("a signed-in profile"));
        let stage = Stage::new(1280, 720).unwrap();
        let spotify = Spotify::start(&stage, 1280, 720, &user_data).unwrap();
        spotify.page_view.set_muted(true).unwrap();
        let ask = |id: u32, question: Question| -> Option<Box<Answer>> {
            spotify.command(&Command::Ask { id, question }).unwrap();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(40);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in spotify.take_reports() {
                    if let Report::Answer(answer) = report
                        && answer.answer == id
                    {
                        return Some(answer);
                    }
                }
            }
            None
        };
        std::thread::sleep(std::time::Duration::from_secs(1));
        let search =
            ask(1, Question::Search { query: "tarkan".into() }).and_then(|answer| answer.search).expect("a search");
        let uris: Vec<String> = search.tracks.iter().take(4).map(|track| track.uri.clone()).collect();
        let mut with_words = 0;
        for (n, uri) in uris.iter().enumerate() {
            let lyrics = ask(10 + n as u32, Question::Lyrics { uri: uri.clone() })
                .and_then(|answer| answer.lyrics)
                .expect("an answer");
            println!(
                "track: synced {}, {} lines, from {:?}, colours {}",
                lyrics.synced,
                lyrics.lines.len(),
                lyrics.provider,
                lyrics.colors.is_some()
            );
            if !lyrics.lines.is_empty() {
                with_words += 1;
            }
        }
        assert!(with_words > 0, "none of {} songs had words", uris.len());
        spotify.close(&stage);
    }

    #[test]
    #[ignore = "asks open.spotify.com"]
    fn pages_a_long_playlist() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全：COM 只在此測試自身執行緒初始化一次，先於一切使用。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data = std::env::temp_dir().join(format!("westplay-spotify-paging-{}", std::process::id()));
        let uri = std::env::var("WESTPLAY_SPOTIFY_PLAYLIST")
            .unwrap_or_else(|_| "spotify:playlist:37i9dQZF1DX4UtSsGT1Sbe".to_owned());
        let stage = Stage::new(1280, 720).unwrap();
        let spotify = Spotify::start(&stage, 1280, 720, &user_data).unwrap();
        spotify.page_view.set_muted(true).unwrap();
        let ask = |id: u32, more: Option<String>| -> Collection {
            let question = Question::Collection { uri: uri.clone(), more };
            spotify.command(&Command::Ask { id, question }).unwrap();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(40);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in spotify.take_reports() {
                    if let Report::Answer(answer) = report
                        && answer.answer == id
                    {
                        return answer.collection.expect("the playlist");
                    }
                }
            }
            panic!("no answer")
        };
        std::thread::sleep(std::time::Duration::from_secs(1));
        let first = ask(1, None);
        println!("first: {} songs of {:?}, more from {:?}", first.tracks.len(), first.item.songs, first.more);
        assert_eq!(first.tracks.len(), 100);
        assert_eq!(first.more.as_deref(), Some("100"));
        let next = ask(2, first.more.clone());
        println!("next: {} songs, more from {:?}", next.tracks.len(), next.more);
        assert!(!next.tracks.is_empty());
        assert_ne!(next.tracks[0].uri, first.tracks[0].uri);
        assert!(first.tracks.iter().all(|track| track.uri != next.tracks[0].uri));
        spotify.close(&stage);
        let _ = std::fs::remove_dir_all(&user_data);
    }

    #[test]
    #[ignore = "plays from open.spotify.com"]
    fn sounds_through_the_truck_speakers() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全：COM 只在此測試自身執行緒初始化一次，先於一切使用。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data =
            std::path::PathBuf::from(std::env::var_os("WESTPLAY_SPOTIFY_PROFILE").expect("a signed-in profile"));
        let stage = Stage::new(1280, 720).unwrap();
        let spotify = Spotify::start(&stage, 1280, 720, &user_data).unwrap();
        spotify.page_view.set_muted(true).unwrap();
        let mut playing = false;
        let pump = |seconds: f64, playing: &mut bool| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in spotify.take_reports() {
                    if let Report::State(state) = report {
                        *playing = state.playing;
                    }
                }
            }
        };
        pump(8.0, &mut playing);
        let head = Head { x: -0.47, y: 1.33, z: 0.32, heading: 0.0, pitch: 0.0 };
        spotify.cab(speakers::in_truck("scania.s_2016"), head, false, 0.0, Equalizer::default(), false).unwrap();
        let query = std::env::var("WESTPLAY_SPOTIFY_QUERY").unwrap_or_else(|_| "tarkan".into());
        spotify.command(&Command::Ask { id: 1, question: Question::Search { query } }).unwrap();
        let mut song = None;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(40);
        while song.is_none() && std::time::Instant::now() < until {
            crate::pump_messages();
            std::thread::sleep(std::time::Duration::from_millis(20));
            for report in spotify.take_reports() {
                if let Report::Answer(answer) = report {
                    song = answer.search.and_then(|search| search.tracks.into_iter().next());
                }
            }
        }
        let song = song.expect("a song to play");
        println!("playing {} ({})", song.name, song.album.name);
        spotify.command(&Command::Volume { percent: 50.0 }).unwrap();
        spotify.command(&Command::Play { context: Some(song.album.uri), track: Some(song.uri) }).unwrap();
        let (mut sounded, mut silent_while_playing) = (0, 0);
        for second in 0..40 {
            if second == 20 {
                println!("next");
                spotify.command(&Command::Next).unwrap();
            }
            pump(1.0, &mut playing);
            let level = spotify.page_view.evaluate("window.westplaySpeakerLevel?.() ?? null").unwrap_or_default();
            println!("  {second:2} s: playing={playing} level={level}");
            let loud =
                serde_json::from_str::<Vec<f64>>(&level).is_ok_and(|ears| ears.iter().take(2).any(|e| *e > 0.00001));
            if loud {
                sounded += 1;
            } else if playing && second > 5 {
                silent_while_playing += 1;
            }
        }
        spotify.command(&Command::Pause).unwrap();
        pump(1.0, &mut playing);
        spotify.close(&stage);
        assert!(sounded > 0, "never heard through the speakers");
        assert!(silent_while_playing <= 3, "silent through the speakers for {silent_while_playing} s while playing");
    }

    #[test]
    #[ignore = "plays from open.spotify.com"]
    fn plays_pauses_and_fades_in_its_own_page() {
        use std::time::{Duration, Instant};
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全：COM 只在此測試自身執行緒初始化一次，先於一切使用。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data =
            std::path::PathBuf::from(std::env::var_os("WESTPLAY_SPOTIFY_PROFILE").expect("a signed-in profile"));
        let stage = Stage::new(1280, 720).unwrap();
        let spotify = Spotify::start(&stage, 1280, 720, &user_data).unwrap();
        spotify.page_view.set_muted(true).unwrap();
        let started = Instant::now();
        let playing = std::cell::Cell::new(false);
        let pump_until = |seconds: f64, until: &dyn Fn() -> bool| -> Option<Duration> {
            let from = Instant::now();
            while from.elapsed().as_secs_f64() < seconds {
                crate::pump_messages();
                std::thread::sleep(Duration::from_millis(10));
                for report in spotify.take_reports() {
                    match report {
                        Report::State(state) => {
                            if state.playing != playing.get() {
                                println!(
                                    "  {:6.2} s: the page says playing={}",
                                    started.elapsed().as_secs_f64(),
                                    state.playing
                                );
                            }
                            playing.set(state.playing);
                        }
                        Report::Timing(timing) => println!("  {}", timing.line()),
                        _ => {}
                    }
                }
                if until() {
                    return Some(from.elapsed());
                }
            }
            None
        };
        let element = || -> serde_json::Value {
            serde_json::from_str(&spotify.page_view.evaluate("window.westplayPlaying?.() ?? null").unwrap_or_default())
                .unwrap_or_default()
        };
        let loudness = |seconds: f64| {
            let mut most: f64 = 0.0;
            let from = Instant::now();
            while from.elapsed().as_secs_f64() < seconds {
                pump_until(0.1, &|| false);
                let level = spotify.page_view.evaluate("window.westplaySpeakerLevel?.() ?? null").unwrap_or_default();
                let ears = serde_json::from_str::<Vec<f64>>(&level).unwrap_or_default();
                most = ears.iter().take(2).fold(most, |a, b| a.max(*b));
            }
            most
        };
        pump_until(8.0, &|| false);
        let head = Head { x: -0.47, y: 1.33, z: 0.32, heading: 0.0, pitch: 0.0 };
        spotify.cab(speakers::in_truck("scania.s_2016"), head, false, 0.0, Equalizer::default(), false).unwrap();
        let query = std::env::var("WESTPLAY_SPOTIFY_QUERY").unwrap_or_else(|_| "tarkan".into());
        spotify.command(&Command::Ask { id: 1, question: Question::Search { query } }).unwrap();
        let mut song = None;
        let until = Instant::now() + Duration::from_secs(40);
        while song.is_none() && Instant::now() < until {
            crate::pump_messages();
            std::thread::sleep(Duration::from_millis(20));
            for report in spotify.take_reports() {
                if let Report::Answer(answer) = report {
                    song = answer.search.and_then(|search| search.tracks.into_iter().next());
                }
            }
        }
        let song = song.expect("a song to play");
        println!("playing a song of {}", song.album.name);
        spotify.command(&Command::Play { context: Some(song.album.uri), track: Some(song.uri) }).unwrap();
        let took = pump_until(20.0, &|| playing.get());
        println!("play: the page playing after {took:?}");
        assert!(took.is_some(), "never played");
        pump_until(3.0, &|| false);

        let full = element()["volume"].as_f64().expect("an element playing");
        let loud = loudness(1.5);
        spotify.command(&Command::Fade { level: 0.1 }).unwrap();
        pump_until(0.2, &|| false);
        let faded = element()["volume"].as_f64().unwrap_or(-1.0);
        let quiet = loudness(1.5);
        spotify.command(&Command::Fade { level: 1.0 }).unwrap();
        pump_until(0.2, &|| false);
        let back = element()["volume"].as_f64().unwrap_or(-1.0);
        println!("fade: volume {full:.3} → {faded:.3} → {back:.3}; loudest ear {loud:.4} → {quiet:.4}");
        assert!((faded - full * 0.1).abs() < 0.01 && (back - full).abs() < 0.001, "the fade didn't set the volume");
        assert!(quiet < loud * 0.5, "the fade wasn't heard through the speakers");

        spotify.command(&Command::Pause).unwrap();
        let paused = pump_until(5.0, &|| !playing.get());
        println!("pause: the page paused after {paused:?}");
        assert!(paused.is_some_and(|took| took < Duration::from_secs(2)), "pausing took {paused:?}");
        spotify.command(&Command::Play { context: None, track: None }).unwrap();
        let resumed = pump_until(10.0, &|| playing.get());
        println!("play on: the page playing after {resumed:?}");
        let button = spotify
            .view
            .evaluate("document.querySelector('[data-testid=\"control-button-playpause\"]')?.getAttribute('aria-label') ?? 'none'")
            .unwrap_or_default();
        println!("  element {}, the page's button {button}", element());
        if resumed.is_none() {
            pump_until(12.0, &|| false);
        }
        assert!(resumed.is_some_and(|took| took < Duration::from_secs(2)), "playing on took {resumed:?}");
        pump_until(2.0, &|| false);

        for round in 0..3 {
            spotify.command(&Command::Pause).unwrap();
            pump_until(0.15, &|| false);
            spotify.command(&Command::Play { context: None, track: None }).unwrap();
            pump_until(3.0, &|| false);
            let ended = element();
            println!("pause, then play on: playing={} element {ended}", playing.get());
            assert!(playing.get() && ended["paused"] == false, "round {round}: stopped after a pause and a play on");
            spotify.command(&Command::Pause).unwrap();
            pump_until(1.0, &|| false);
            spotify.command(&Command::Play { context: None, track: None }).unwrap();
            pump_until(0.1 + 0.1 * round as f64, &|| false);
            spotify.command(&Command::Pause).unwrap();
            let heard = loudness(3.0);
            println!("paused, play on, then pause: playing={} element {} loudest {heard:.4}", playing.get(), element());
            assert!(!playing.get(), "round {round}: playing after a play on and a pause");
            assert!(heard < 0.01, "round {round}: heard ({heard:.4}) as its pause was kept");
            spotify.command(&Command::Play { context: None, track: None }).unwrap();
            pump_until(3.0, &|| playing.get());
        }

        spotify.command(&Command::Next).unwrap();
        pump_until(8.0, &|| false);
        spotify.command(&Command::Pause).unwrap();
        pump_until(1.0, &|| false);
        spotify.close(&stage);
    }
    #[test]
    fn shape_checks_hold_at_the_edges() {
        assert!(offset_shape_ok("0") && offset_shape_ok("123456"));
        assert!(!offset_shape_ok("") && !offset_shape_ok("1234567") && !offset_shape_ok("12a"));
        assert!(!track_uri_ok("spotify:track:short"));
        assert!(!track_uri_ok("spotify:track:4cOdK2wGLETKBW3PvgPWq!"));
        assert!(ask_shape_rejected(&Command::Ask {
            id: 1,
            question: Question::Lyrics { uri: "spotify:album:4cOdK2wGLETKBW3PvgPWqT".into() },
        }));
        assert!(!ask_shape_rejected(&Command::Pause));
    }

    #[test]
    fn timing_line_shows_steps_only_when_slow() {
        let edge = Timing { action: "play", sounding: Some(1500), steps: "command 1".into() };
        assert_eq!(edge.line(), "[spotify] play: sound in 1500 ms");
        let slow = Timing { action: "play", sounding: Some(1501), steps: "command 1".into() };
        assert_eq!(slow.line(), "[spotify] play: sound in 1501 ms (steps: command 1)");
        assert_eq!(sanitise_steps("a/b<c>"), "abc>");
        assert_eq!(sanitise_steps(&"x".repeat(3000)).len(), 2400);
    }

    #[test]
    fn page_notes_and_messages_hold_at_the_edges() {
        assert_eq!(decode_page_message(r#"{"speakers":"no media element found"}"#),
            Some(PageSaid::SpeakerNote("no media element found".into())));
        let long = format!(r#"{{"speakers":"through the speakers ({})"}}"#, "x".repeat(60));
        assert_eq!(decode_page_message(&long), None);
        assert_eq!(decode_page_message(r#"{"answer":4294967296,"home":{"sections":"x"}}"#), None);
        // 鍵序不屬協議，解析後比對，避免 serde_json 功能旗標影響測試。
        let state: serde_json::Value = serde_json::from_str(&state_message(None, true)).unwrap();
        assert_eq!(state, serde_json::json!({"type":"spotify","signedIn":null,"playing":null,"signingIn":true}));
        let playback: serde_json::Value = serde_json::from_str(&playback_message(None)).unwrap();
        assert_eq!(playback, serde_json::json!({"type":"spotifyPlayback","playback":null}));
    }
}
