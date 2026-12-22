//! Apple Music 駕駛室播放核心（YestPlay 自家實現）。
//!
//! 播放本身交給隱藏的 Apple Music 網頁播放器（music.apple.com）與其 MusicKit；
//! 本模組只負責三件事：把駕駛室應用的指令轉交頁面、把頁面回報的狀態／答案／
//! 播放進度過濾成應用可顯示的欄位、以及把車廂喇叭與駕駛位置等聲音環境通知頁面。
//! 登入走 Apple 自己的登入視窗（signin 模組），帳戶憑證與權杖不經過本模組，
//! 亦不記錄、不保存；登出只清除此 WebView 設定檔內的 Apple cookie。
//! 未登入或無訂閱時，Apple Music 播放每首歌的試聽片段，此為其網頁播放器行為。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;

use crate::signin::{self, Confirming, Progress, SignInWindow};
use crate::speakers::{self, Equalizer, Head, Speaker};
use crate::webview::{self, OffscreenWebView, Stage};

/// Apple Music 網頁播放器首頁。
pub const HOME: &str = "https://music.apple.com/";

/// 駕駛室應用向 Apple Music 發出的指令（協定鍵與欄位順序固定）。
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "action", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Command {
    Start,
    SignIn,
    SignOut,
    Ask {
        id: u32,
        question: Question,
    },
    Play {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        songs: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shuffle: Option<bool>,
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
    Shuffle {
        on: bool,
    },
    Repeat {
        mode: Repeat,
    },
    Jump {
        offset: u32,
    },
    Favorite {
        id: String,
        on: bool,
    },
    Add {
        id: String,
    },
}

impl Command {
    fn goes_to_page(&self) -> bool {
        !matches!(self, Command::Start | Command::SignIn)
    }
}

/// 主機通知頁面的車廂聲音環境（駕駛室頁面無權發送此類訊息）。
#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(tag = "action", rename_all = "camelCase")]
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

/// 上次通知頁面的車廂狀態快照；頁面重新載入時按原訊息重播。
#[derive(Debug, Default)]
struct CabSnapshot {
    last_speakers: Option<Option<Vec<Speaker>>>,
    last_head: Option<Head>,
    last_camera: Option<(bool, f32)>,
    last_equalizer: Option<Equalizer>,
    last_spectrum: Option<bool>,
    replay_messages: [Option<String>; 5],
}

/// 音樂應用向 Apple Music 提出的問題。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "ask", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Question {
    Home,
    New,
    Radio,
    Browse,
    Curator {
        id: String,
    },
    Search {
        query: String,
    },
    Collection {
        id: String,
    },
    Artist {
        id: String,
    },
    Library {
        shelf: Shelf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sort: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
    },
    Lyrics {
        id: String,
    },
}

/// 文字長度落在範圍內且每個位元組都合規，才准進入頁面請求的網址。
fn bounded_text(value: &str, min: usize, max: usize, allowed: impl Fn(u8) -> bool) -> bool {
    (min..=max).contains(&value.len()) && value.bytes().all(allowed)
}

fn keep_sort_name(sort: String) -> Option<String> {
    bounded_text(&sort, 1, 40, |b| b.is_ascii_alphabetic() || b == b'-' || b == b'.').then_some(sort)
}

fn keep_folder_id(folder: String) -> Option<String> {
    let acceptable = folder
        .strip_prefix("library-playlist-folders:")
        .is_some_and(|id| bounded_text(id, 1, 64, |b| b.is_ascii_alphanumeric() || b == b'.'));
    acceptable.then_some(folder)
}

fn lyric_id_acceptable(id: &str) -> bool {
    if let Some(key) = id.strip_prefix("songs:") {
        return bounded_text(key, 1, 20, |b| b.is_ascii_digit());
    }
    match id.strip_prefix("library-songs:") {
        Some(key) => bounded_text(key, 1, 64, |b| b.is_ascii_alphanumeric() || b == b'.'),
        None => false,
    }
}

impl Question {
    /// 只保留可安全放入頁面請求網址的部分：排序名稱、資料庫資料夾、語言標籤與歌曲識別碼；
    /// 不合規者一律剔除（歌詞識別碼不合規時清空，即不查歌詞）。
    fn sanitized(self) -> Self {
        match self {
            Question::Library { shelf, sort, folder, language } => Question::Library {
                shelf,
                sort: sort.and_then(keep_sort_name),
                folder: folder.and_then(keep_folder_id),
                language: language.filter(|tag| crate::is_language_tag(tag)),
            },
            Question::Lyrics { id } => Question::Lyrics {
                id: if lyric_id_acceptable(&id) { id } else { String::new() },
            },
            other => other,
        }
    }
}

/// 資料庫清單類別。
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Shelf {
    Recent,
    Playlists,
    Artists,
    Albums,
    Songs,
}

/// 重複播放模式。
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Repeat {
    Off,
    All,
    One,
}

/// 卡片或列所代表的內容種類。
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Album,
    Playlist,
    Artist,
    Station,
    Song,
    Curator,
    Folder,
}

/// 卡片或列：識別碼、名稱、出處、編輯備註、封面與封面顏色。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub wide: Option<String>,
    pub color: String,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub live: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
}

/// 歌曲：名稱、歌手、專輯、封面、長度與收藏狀態。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub album_id: Option<String>,
    #[serde(default)]
    pub artist_id: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
    pub color: String,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
}

/// 頁面區塊的呈現樣式。
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Style {
    Hero,
    Shelf,
    Recent,
    Songs,
}

/// 頁面的一個區塊（標題、樣式、卡片與歌曲）。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Section {
    #[serde(default)]
    pub title: String,
    pub style: Style,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub songs: Vec<Track>,
}

/// 首頁／新發行／電台／分類頁：依序排列的區塊。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Page {
    #[serde(default)]
    pub sections: Vec<Section>,
}

/// 專輯或播放清單頁。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Collection {
    pub item: Item,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub tracks: Vec<Track>,
}

/// 歌手頁：熱門歌曲與其後區塊。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct ArtistPage {
    pub item: Item,
    #[serde(default)]
    pub top: Vec<Track>,
    #[serde(default)]
    pub sections: Vec<Section>,
}

/// 搜尋結果分組。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Results {
    #[serde(default)]
    pub top: Vec<Item>,
    #[serde(default)]
    pub songs: Vec<Track>,
    #[serde(default)]
    pub artists: Vec<Item>,
    #[serde(default)]
    pub albums: Vec<Item>,
    #[serde(default)]
    pub playlists: Vec<Item>,
    #[serde(default)]
    pub stations: Vec<Item>,
}

/// 資料庫清單：卡片或歌曲，連同可用排序與目前排序。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct LibraryShelf {
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub songs: Vec<Track>,
    #[serde(default)]
    pub sorts: Vec<SortOption>,
    #[serde(default)]
    pub sort: Option<String>,
}

/// 一個排序選項（識別碼與顯示名稱）。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct SortOption {
    pub id: String,
    #[serde(default)]
    pub label: String,
}

/// 對問題的回覆；failed 表示 Apple Music 未能回覆。
#[derive(Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Answer {
    #[serde(rename(serialize = "id"))]
    pub answer: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio: Option<Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browse: Option<Vec<Item>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curator: Option<Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<Results>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<Collection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<ArtistPage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<LibraryShelf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<crate::lyrics::Lyrics>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
}

/// 歌曲播放來源（應用請求時所指的專輯／清單等）。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Context {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub kind: Kind,
}

/// 目前播放：歌曲、來源、進度、試聽與否、選項、音量與後續歌曲。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Playback {
    #[serde(default)]
    pub track: Option<Track>,
    #[serde(default)]
    pub context: Option<Context>,
    pub playing: bool,
    #[serde(default)]
    pub loading: bool,
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub preview: bool,
    #[serde(default)]
    pub shuffle: bool,
    pub repeat: Repeat,
    #[serde(default)]
    pub volume: Option<f64>,
    #[serde(default)]
    pub next: Vec<Track>,
}

/// 頁面登入與播放狀態；頭像僅限 Apple 圖片主機。
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub signed_in: bool,
    pub playing: bool,
    #[serde(default)]
    pub avatar: Option<String>,
}

impl State {
    /// 頭像只在已登入且位於 Apple 圖片主機時保留，其餘一律清除。
    fn sanitized(mut self) -> Self {
        let keep = self.signed_in && self.avatar.as_deref().is_some_and(on_apple_image_host);
        if !keep {
            self.avatar = None;
        }
        self
    }
}

/// 是否為 Apple 圖片主機的 https 網址（is 加數字編號，再接固定主機尾段）。
fn on_apple_image_host(url: &str) -> bool {
    let Some(after_is) = url.strip_prefix("https://is") else { return false };
    let digit_count = after_is.bytes().take_while(u8::is_ascii_digit).count();
    digit_count > 0 && after_is[digit_count..].starts_with("-ssl.mzstatic.com/")
}

/// 本模組向主機回報的事件。
#[derive(Debug, PartialEq)]
pub enum Report {
    Spectrum(Vec<u8>),
    State(State),
    SignInWindow(bool),
    Confirming(bool),
    Answer(Box<Answer>),
    Playback(Option<Box<Playback>>),
    Timing(Timing),
}

/// 一次播放／下一首／上一首的耗時（毫秒），僅供記錄。
#[derive(Clone, Debug, PartialEq)]
pub struct Timing {
    pub action: &'static str,
    pub queued: u64,
    pub sounding: Option<u64>,
    pub full: bool,
    pub steps: String,
}

/// 播放步驟只保留種類字母、時間數字與少數符號，並截斷長度，避免頁面夾帶其他內容。
fn scrub_steps(reported: &str) -> String {
    reported
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | ',' | '>' | '!' | ':'))
        .take(2400)
        .collect()
}

/// 慢於此毫秒數（或一直無聲）才在記錄中附上步驟明細。
const SLOW_PLAY_MS: u64 = 3000;

impl Timing {
    /// 組裝一行耗時記錄；步驟明細只在緩慢時附上，指出時間花在哪一步。
    pub fn line(&self) -> String {
        let kind = match self.full {
            true => "a full song",
            false => "a preview",
        };
        let (sound, slow) = match self.sounding {
            Some(ms) => (format!("sound in {ms} ms"), ms > SLOW_PLAY_MS),
            None => ("no sound in 20 s".to_string(), true),
        };
        let steps = match (slow, self.steps.is_empty()) {
            (true, false) => format!(" (steps: {})", self.steps),
            _ => String::new(),
        };
        format!("[apple music] {}, {kind}: ready in {} ms, {sound}{steps}", self.action, self.queued)
    }
}

/// Apple Music 隱藏播放器主體。
pub struct AppleMusic {
    web_view: OffscreenWebView,
    sign_in_window: RefCell<Option<SignInWindow>>,
    awaiting_confirmation: Confirming,
    queued_reports: RefCell<Vec<Report>>,
    pending_questions: RefCell<PendingQuestions>,
    cab_snapshot: RefCell<CabSnapshot>,
}

/// 尚未收到回覆的問題（依編號保存，頁面重載後重問）。
#[derive(Debug, Default)]
struct PendingQuestions(BTreeMap<u32, String>);

impl PendingQuestions {
    const CAP: usize = 32;

    /// 記錄已送出的問題；超出上限時由最舊的開始淘汰。
    fn record(&mut self, id: u32, sent: String) {
        self.0.insert(id, sent);
        while self.0.len() > Self::CAP {
            self.0.pop_first();
        }
    }

    fn resolve(&mut self, id: u32) {
        self.0.remove(&id);
    }

    /// 全部待回覆問題的送出內容，由舊至新。
    fn snapshot(&self) -> Vec<String> {
        self.0.values().cloned().collect()
    }
}

impl AppleMusic {
    /// 底層 WebView（供效能統計其程序）。
    pub fn view(&self) -> &OffscreenWebView {
        &self.web_view
    }

    /// 在舞台上建立隱藏的 Apple Music WebView：先注入車廂聲音腳本，再注入頁面腳本，最後載入首頁。
    pub fn start(stage: &Stage, width: u32, height: u32, user_data: &Path) -> Result<Self, webview::Error> {
        let view = OffscreenWebView::new(stage, width, height, user_data)?;
        view.log_as("apple music")?;
        view.show(false)?;
        stage.add(&view, false)?;
        view.add_startup_script(concat!(include_str!("cab_sound.js"), "\n", include_str!("apple_music.js")))?;
        view.navigate(HOME)?;
        Ok(Self {
            web_view: view,
            sign_in_window: RefCell::new(None),
            awaiting_confirmation: Confirming::default(),
            queued_reports: RefCell::new(Vec::new()),
            pending_questions: RefCell::default(),
            cab_snapshot: RefCell::default(),
        })
    }

    /// 通知頁面車廂聲音環境：只在有變化時送出（頭部位置先行，因喇叭音量依其位置設定；
    /// 相機距離以四分一米為單位取整，未在車外時歸零）。
    pub fn cab(
        &self,
        speakers: Option<&[Speaker]>,
        head: Head,
        outside: bool,
        distance: f32,
        equalizer: Equalizer,
        spectrum: bool,
    ) -> windows::core::Result<()> {
        let mut snapshot = self.cab_snapshot.borrow_mut();
        if snapshot.last_head != Some(head) && head.is_sound() {
            snapshot.last_head = Some(head);
            self.dispatch_cab_notice(&mut snapshot, 1, &CabNotice::Head { head })?;
        }
        if snapshot.last_speakers.as_ref().map(Option::as_deref) != Some(speakers) {
            let owned = speakers.map(<[_]>::to_vec);
            snapshot.last_speakers = Some(owned.clone());
            self.dispatch_cab_notice(&mut snapshot, 0, &CabNotice::Speakers { speakers: owned })?;
        }
        let camera = (outside, if outside { (distance * 4.0).round() / 4.0 } else { 0.0 });
        if snapshot.last_camera != Some(camera) && camera.1.is_finite() {
            snapshot.last_camera = Some(camera);
            let notice = CabNotice::Outside { on: camera.0, distance: camera.1 };
            self.dispatch_cab_notice(&mut snapshot, 2, &notice)?;
        }
        if snapshot.last_equalizer != Some(equalizer) {
            snapshot.last_equalizer = Some(equalizer);
            self.dispatch_cab_notice(&mut snapshot, 3, &CabNotice::Equalizer { equalizer })?;
        }
        if snapshot.last_spectrum != Some(spectrum) {
            snapshot.last_spectrum = Some(spectrum);
            self.dispatch_cab_notice(&mut snapshot, 4, &CabNotice::Spectrum { on: spectrum })?;
        }
        Ok(())
    }

    /// 序列化一則車廂通知、存入重播槽位，再送往頁面。
    fn dispatch_cab_notice(
        &self,
        snapshot: &mut CabSnapshot,
        slot: usize,
        notice: &CabNotice,
    ) -> windows::core::Result<()> {
        let message = serde_json::to_string(notice).unwrap_or_default();
        snapshot.replay_messages[slot] = Some(message.clone());
        self.web_view.post_json(&message)
    }

    /// 執行駕駛室指令：登入開桌面視窗，提問先過濾並登記待回覆，其餘轉交頁面。
    pub fn command(&self, command: &Command) -> windows::core::Result<()> {
        match command {
            Command::SignIn => {
                self.show_sign_in_window();
                Ok(())
            }
            Command::Ask { id, question } => {
                let sanitized = Command::Ask { id: *id, question: question.clone().sanitized() };
                let sent = serde_json::to_string(&sanitized).unwrap_or_default();
                self.pending_questions.borrow_mut().record(*id, sent.clone());
                self.web_view.post_json(&sent)
            }
            _ if command.goes_to_page() => self.web_view.post_json(&serde_json::to_string(command).unwrap_or_default()),
            _ => Ok(()),
        }
    }

    /// 開啟 Apple 登入視窗；已開啟時只把它帶到前景。
    fn show_sign_in_window(&self) {
        let mut sign_in_window = self.sign_in_window.borrow_mut();
        if let Some(window) = sign_in_window.as_ref() {
            window.bring_forward();
            return;
        }
        match SignInWindow::open(self.web_view.environment(), &signin::APPLE_MUSIC) {
            Ok(window) => {
                *sign_in_window = Some(window);
                self.queued_reports.borrow_mut().push(Report::SignInWindow(true));
            }
            Err(e) => crate::startup::mark(&format!("host: the Apple Music sign-in window couldn't open: {e}")),
        }
    }

    /// 取走自上次呼叫以來累積的全部回報（登入視窗開關、頁面狀態／答案／播放／頻譜／耗時）。
    pub fn take_reports(&self) -> Vec<Report> {
        let mut reports = std::mem::take(&mut *self.queued_reports.borrow_mut());
        self.poll_sign_in_window(&mut reports);
        for message in self.web_view.take_page_messages() {
            if let Some(bars) = speakers::read_spectrum(&message) {
                reports.push(Report::Spectrum(bars));
                continue;
            }
            if let Some(event) = decode_page_event(&message) {
                self.apply_page_event(event, &mut reports);
            }
        }
        let latest_signed_in = reports.iter().rev().find_map(|report| match report {
            Report::State(state) => Some(state.signed_in),
            _ => None,
        });
        if self.awaiting_confirmation.ended(latest_signed_in) {
            reports.push(Report::Confirming(false));
        }
        reports
    }

    /// 登入視窗已關閉或完成登入時收尾；完成登入後重新載入播放器並開始等待頁面確認。
    fn poll_sign_in_window(&self, reports: &mut Vec<Report>) {
        let progress = self.sign_in_window.borrow().as_ref().map(SignInWindow::progress);
        let Some(progress @ (Progress::SignedIn | Progress::Closed)) = progress else { return };
        self.sign_in_window.borrow_mut().take();
        reports.push(Report::SignInWindow(false));
        if progress == Progress::SignedIn {
            let _ = self.web_view.navigate(HOME);
            self.awaiting_confirmation.start();
            reports.push(Report::Confirming(true));
        }
    }

    fn apply_page_event(&self, event: PageEvent, reports: &mut Vec<Report>) {
        match event {
            PageEvent::SignedOut => {
                let _ = self.web_view.delete_cookies();
                let _ = self.web_view.navigate(HOME);
            }
            PageEvent::Ready => self.replay_to_fresh_page(),
            PageEvent::Timing(timing) => reports.push(Report::Timing(timing)),
            PageEvent::State(state) => reports.push(Report::State(state)),
            PageEvent::Answer(answer) => {
                self.pending_questions.borrow_mut().resolve(answer.answer);
                reports.push(Report::Answer(answer));
            }
            PageEvent::Playback(playback) => reports.push(Report::Playback(playback)),
        }
    }

    /// 頁面重新載入後：重播車廂狀態，再重問尚未收到回覆的問題。
    fn replay_to_fresh_page(&self) {
        for replayed in self.cab_snapshot.borrow().replay_messages.iter().flatten() {
            let _ = self.web_view.post_json(replayed);
        }
        for sent in self.pending_questions.borrow().snapshot() {
            let _ = self.web_view.post_json(&sent);
        }
    }

    /// WebView 自上次查詢後是否失敗（失敗後由主機關閉並在需要時重啟）。
    pub fn failed(&self) -> bool {
        self.web_view.take_failure().is_some()
    }

    /// 把 WebView 移出舞台；本體釋放時一併關閉。
    pub fn close(self, stage: &Stage) {
        let _ = stage.remove(&self.web_view);
    }
}

/// 頁面回報訊息解碼後的事件。
#[derive(Debug, PartialEq)]
enum PageEvent {
    SignedOut,
    Ready,
    Timing(Timing),
    State(State),
    Answer(Box<Answer>),
    Playback(Option<Box<Playback>>),
}

/// 解碼頁面訊息；只認既定欄位，其餘內容一律丟棄，無法辨識者回傳 None。
fn decode_page_event(message: &str) -> Option<PageEvent> {
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    let flag = |key: &str| value.get(key).and_then(serde_json::Value::as_bool) == Some(true);
    if flag("signedOut") {
        return Some(PageEvent::SignedOut);
    }
    if flag("ready") {
        return Some(PageEvent::Ready);
    }
    if let Some(timing) = value.get("timing") {
        return parse_timing(timing).map(PageEvent::Timing);
    }
    if value.get("answer").is_some() {
        return parse_answer(value).map(|answer| PageEvent::Answer(Box::new(answer)));
    }
    if let Some(playback) = value.get("playback") {
        return parse_playback(playback);
    }
    serde_json::from_value::<State>(value).ok().map(|state| PageEvent::State(state.sanitized()))
}

fn parse_timing(timing: &serde_json::Value) -> Option<Timing> {
    let action = match timing.get("action").and_then(serde_json::Value::as_str) {
        Some("next") => "next",
        Some("previous") => "previous",
        _ => "play",
    };
    Some(Timing {
        action,
        queued: timing.get("queued")?.as_u64()?,
        sounding: timing.get("sounding").and_then(serde_json::Value::as_u64),
        full: timing.get("full").and_then(serde_json::Value::as_bool).unwrap_or(false),
        steps: scrub_steps(timing.get("steps").and_then(serde_json::Value::as_str).unwrap_or("")),
    })
}

/// 答案無法解析時（Apple 更改了回報格式）以 failed 回覆，免得應用一直等待。
fn parse_answer(value: serde_json::Value) -> Option<Answer> {
    match serde_json::from_value::<Answer>(value.clone()) {
        Ok(mut answer) => {
            answer.lyrics = answer.lyrics.map(crate::lyrics::Lyrics::checked);
            Some(answer)
        }
        Err(_) => {
            let id = value.get("answer").and_then(serde_json::Value::as_u64)?;
            Some(Answer { answer: u32::try_from(id).ok()?, failed: true, ..Default::default() })
        }
    }
}

fn parse_playback(playback: &serde_json::Value) -> Option<PageEvent> {
    if playback.is_null() {
        return Some(PageEvent::Playback(None));
    }
    serde_json::from_value::<Playback>(playback.clone())
        .ok()
        .map(|parsed| PageEvent::Playback(Some(Box::new(parsed))))
}

/// 組裝給駕駛室頁面的登入／播放狀態訊息。
pub fn state_message(state: Option<&State>, signing_in: bool) -> String {
    serde_json::json!({
        "type": "appleMusic",
        "signedIn": state.map(|s| s.signed_in),
        "playing": state.map(|s| s.playing),
        "signingIn": signing_in,
        "avatar": state.and_then(|s| s.avatar.as_deref()),
    })
    .to_string()
}

/// 組裝給駕駛室頁面的問題回覆訊息。
pub fn answer_message(answer: &Answer) -> String {
    let mut message = serde_json::to_value(answer).unwrap_or_default();
    message["type"] = "appleMusicAnswer".into();
    message.to_string()
}

/// 組裝給駕駛室頁面的播放狀態訊息。
pub fn playback_message(playback: Option<&Playback>) -> String {
    serde_json::json!({ "type": "appleMusicPlayback", "playback": playback }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_cabin_pages_commands() {
        let ask: Command =
            serde_json::from_str(r#"{"action":"ask","id":3,"question":{"ask":"library","shelf":"albums"}}"#).unwrap();
        assert_eq!(
            ask,
            Command::Ask {
                id: 3,
                question: Question::Library { shelf: Shelf::Albums, sort: None, folder: None, language: None }
            }
        );
        assert_eq!(
            serde_json::from_str::<Command>(r#"{"action":"ask","id":4,"question":{"ask":"new"}}"#).unwrap(),
            Command::Ask { id: 4, question: Question::New }
        );
        let play: Command = serde_json::from_str(r#"{"action":"play","id":"albums:1","index":2}"#).unwrap();
        assert_eq!(play, Command::Play { id: Some("albums:1".into()), songs: None, index: Some(2), shuffle: None });
        assert_eq!(
            serde_json::from_str::<Command>(r#"{"action":"play"}"#).unwrap(),
            Command::Play { id: None, songs: None, index: None, shuffle: None }
        );
        assert_eq!(
            serde_json::from_str::<Command>(r#"{"action":"favorite","id":"songs:9","on":true}"#).unwrap(),
            Command::Favorite { id: "songs:9".into(), on: true }
        );
        assert_eq!(serde_json::from_str::<Command>(r#"{"action":"start"}"#).unwrap(), Command::Start);
        assert!(serde_json::from_str::<Command>(r#"{"action":"explode"}"#).is_err());
    }

    #[test]
    fn passes_the_page_its_commands_as_the_app_sent_them() {
        let ask = Command::Ask { id: 9, question: Question::Search { query: "tarkan".into() } };
        assert_eq!(
            serde_json::to_string(&ask).unwrap(),
            r#"{"action":"ask","id":9,"question":{"ask":"search","query":"tarkan"}}"#
        );
        assert_eq!(
            serde_json::to_string(&Command::Play {
                id: None,
                songs: Some(vec!["songs:1".into()]),
                index: Some(0),
                shuffle: None
            })
            .unwrap(),
            r#"{"action":"play","songs":["songs:1"],"index":0}"#
        );
        assert!(ask.goes_to_page() && Command::SignOut.goes_to_page());
        assert!(!Command::Start.goes_to_page() && !Command::SignIn.goes_to_page());
    }

    #[test]
    fn passes_the_page_only_a_songs_id_for_its_words() {
        let sanitized = |id: &str| match (Question::Lyrics { id: id.into() }).sanitized() {
            Question::Lyrics { id } => id,
            other => panic!("{other:?}"),
        };
        assert_eq!(sanitized("songs:1440818839"), "songs:1440818839");
        assert_eq!(sanitized("library-songs:i.4ZqWbGRCo0k6"), "library-songs:i.4ZqWbGRCo0k6");
        assert_eq!(sanitized("songs:1/../me"), "");
        assert_eq!(sanitized("albums:1"), "");
    }

    #[test]
    fn passes_the_page_only_safe_parts_of_a_librarys_question() {
        let asked = |sort: &str, folder: &str, language: &str| {
            Question::Library {
                shelf: Shelf::Playlists,
                sort: Some(sort.into()),
                folder: Some(folder.into()),
                language: Some(language.into()),
            }
            .sanitized()
        };
        assert_eq!(
            asked("-dateAdded", "library-playlist-folders:p.Ab12", "tr"),
            Question::Library {
                shelf: Shelf::Playlists,
                sort: Some("-dateAdded".into()),
                folder: Some("library-playlist-folders:p.Ab12".into()),
                language: Some("tr".into()),
            }
        );
        assert_eq!(
            asked("name&ids=x", "library-playlist-folders:../../me/x", "tr&l=x"),
            Question::Library { shelf: Shelf::Playlists, sort: None, folder: None, language: None }
        );
        assert_eq!(
            asked("name", "p.1", "zh-Hans-CN"),
            Question::Library {
                shelf: Shelf::Playlists,
                sort: Some("name".into()),
                folder: None,
                language: Some("zh-Hans-CN".into()),
            }
        );
    }

    #[test]
    #[ignore = "plays from music.apple.com"]
    fn times_playing_in_the_hidden_web_player() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // SAFETY: 在此測試自己的執行緒上初始化 COM 一次，先於任何使用。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let own = std::env::var_os("WESTPLAY_APPLE_MUSIC_PROFILE").map(std::path::PathBuf::from);
        let user_data = own.clone().unwrap_or_else(|| {
            std::env::temp_dir().join(format!("westplay-apple-music-timing-{}", std::process::id()))
        });
        let stage = Stage::new(1280, 720).unwrap();
        let music = AppleMusic::start(&stage, 1280, 720, &user_data).unwrap();
        music.web_view.set_muted(true).unwrap();
        let mut timings = Vec::new();
        let mut ready = false;
        let pump = |seconds: u64, timings: &mut Vec<Timing>, ready: &mut bool| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in music.take_reports() {
                    match report {
                        Report::Timing(timing) => {
                            println!("{} [steps: {}]", timing.line(), timing.steps);
                            timings.push(timing);
                        }
                        Report::State(_) => *ready = true,
                        Report::Playback(Some(playback)) => println!(
                            "  playback: {} playing={} loading={} at {:.2} s",
                            playback.track.as_ref().map_or("-", |t| t.name.as_str()),
                            playback.playing,
                            playback.loading,
                            playback.position
                        ),
                        _ => {}
                    }
                }
            }
        };
        for _ in 0..30 {
            pump(1, &mut timings, &mut ready);
            if ready {
                break;
            }
        }
        assert!(ready, "the web player said nothing");
        music.command(&Command::Volume { percent: 2.0 }).unwrap();
        let head = Head { x: -0.47, y: 1.33, z: 0.32, heading: 0.0, pitch: 0.0 };
        music.cab(speakers::in_truck("scania.s_2016"), head, false, 0.0, Equalizer::default(), false).unwrap();
        music
            .command(&Command::Play {
                id: Some(std::env::var("WESTPLAY_ALBUM").unwrap_or_else(|_| "albums:499332675".into())),
                songs: None,
                index: None,
                shuffle: Some(false),
            })
            .unwrap();
        pump(12, &mut timings, &mut ready);
        for _ in 0..2 {
            music.command(&Command::Next).unwrap();
            pump(10, &mut timings, &mut ready);
        }
        music.command(&Command::Previous).unwrap();
        pump(10, &mut timings, &mut ready);
        music.command(&Command::Pause).unwrap();
        pump(1, &mut timings, &mut ready);
        music.close(&stage);
        if own.is_none() {
            let _ = std::fs::remove_dir_all(&user_data);
        }
        assert_eq!(timings.len(), 3, "{timings:?}");
        for timing in &timings {
            assert!(timing.sounding.is_some(), "{} never sounded", timing.action);
            assert!(!timing.steps.is_empty(), "{} has no steps", timing.action);
        }
    }

    #[test]
    fn tells_the_page_the_cab() {
        let head = Head { x: 0.0, y: 0.3, z: 0.1, heading: 0.0, pitch: 0.0 };
        assert_eq!(
            serde_json::to_string(&CabNotice::Head { head }).unwrap(),
            r#"{"action":"head","x":0.0,"y":0.3,"z":0.1,"heading":0.0,"pitch":0.0}"#
        );
        assert_eq!(
            serde_json::to_string(&CabNotice::Speakers { speakers: None }).unwrap(),
            r#"{"action":"speakers","speakers":null}"#
        );
        assert!(
            serde_json::to_string(&CabNotice::Speakers { speakers: speakers::in_truck("scania.s_2016").map(<[_]>::to_vec) })
                .unwrap()
                .starts_with(r#"{"action":"speakers","speakers":[{"#)
        );
        assert_eq!(
            serde_json::to_string(&CabNotice::Outside { on: true, distance: 6.25 }).unwrap(),
            r#"{"action":"outside","on":true,"distance":6.25}"#
        );
        assert!(serde_json::from_str::<Command>(r#"{"action":"speakers","speakers":null}"#).is_err());
    }

    #[test]
    #[ignore = "plays from music.apple.com"]
    fn plays_on_from_where_it_paused() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // SAFETY: 在此測試自己的執行緒上初始化 COM 一次，先於任何使用。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let own = std::env::var_os("WESTPLAY_APPLE_MUSIC_PROFILE").map(std::path::PathBuf::from);
        let user_data = own.clone().unwrap_or_else(|| {
            std::env::temp_dir().join(format!("westplay-apple-music-resume-{}", std::process::id()))
        });
        let stage = Stage::new(1280, 720).unwrap();
        let music = AppleMusic::start(&stage, 1280, 720, &user_data).unwrap();
        music.web_view.set_muted(true).unwrap();
        let started = std::time::Instant::now();
        let mut said: Vec<(f64, bool, bool, f64)> = Vec::new();
        let mut ready = false;
        let pump = |seconds: f64, said: &mut Vec<(f64, bool, bool, f64)>, ready: &mut bool| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in music.take_reports() {
                    match report {
                        Report::State(_) => *ready = true,
                        Report::Playback(Some(playback)) => {
                            let at = started.elapsed().as_secs_f64();
                            println!(
                                "  {at:6.2} s: playing={} loading={} position={:.2}",
                                playback.playing, playback.loading, playback.position
                            );
                            said.push((at, playback.playing, playback.loading, playback.position));
                        }
                        _ => {}
                    }
                }
            }
        };
        for _ in 0..30 {
            pump(1.0, &mut said, &mut ready);
            if ready {
                break;
            }
        }
        assert!(ready, "the web player said nothing");
        music.command(&Command::Volume { percent: 2.0 }).unwrap();
        let album = std::env::var("WESTPLAY_ALBUM").unwrap_or_else(|_| "albums:499332675".into());
        music.command(&Command::Play { id: Some(album), songs: None, index: None, shuffle: Some(false) }).unwrap();
        pump(14.6, &mut said, &mut ready);
        println!("pause");
        music.command(&Command::Pause).unwrap();
        pump(3.0, &mut said, &mut ready);
        println!("play on");
        music.command(&Command::Play { id: None, songs: None, index: None, shuffle: None }).unwrap();
        pump(5.0, &mut said, &mut ready);
        music.command(&Command::Pause).unwrap();
        pump(1.0, &mut said, &mut ready);
        music.close(&stage);
        if own.is_none() {
            let _ = std::fs::remove_dir_all(&user_data);
        }
        let paused = said.iter().find(|(_, playing, ..)| !playing).expect("it paused").3;
        let after: Vec<f64> = said.iter().skip_while(|(_, playing, ..)| *playing).map(|said| said.3).collect();
        for position in &after {
            assert!(*position >= paused - 0.25, "said {position:.2} s after pausing at {paused:.2} s: {said:?}");
        }
    }

    #[test]
    fn holds_the_questions_not_answered_yet() {
        let mut pending_questions = PendingQuestions::default();
        pending_questions.record(1, "one".into());
        pending_questions.record(2, "two".into());
        pending_questions.resolve(1);
        assert_eq!(pending_questions.snapshot(), vec!["two".to_string()]);
        for id in 3..60 {
            pending_questions.record(id, id.to_string());
        }
        assert_eq!(pending_questions.snapshot().len(), PendingQuestions::CAP);
        assert_eq!(pending_questions.snapshot().last().map(String::as_str), Some("59"));
        assert_eq!(decode_page_event(r#"{"ready":true}"#), Some(PageEvent::Ready));
        assert_eq!(
            decode_page_event(
                r#"{"timing":{"action":"next","queued":420,"sounding":1830,"full":true,"steps":"licence> 12, licence 5020, <b>https://x/?t=1</b>"}}"#
            ),
            Some(PageEvent::Timing(Timing {
                action: "next",
                queued: 420,
                sounding: Some(1830),
                full: true,
                steps: "licence> 12, licence 5020, b>https:xt1b>".into(),
            }))
        );
        assert_eq!(
            Timing { action: "play", queued: 300, sounding: None, full: false, steps: String::new() }.line(),
            "[apple music] play, a preview: ready in 300 ms, no sound in 20 s"
        );
    }

    #[test]
    fn reads_apple_musics_page() {
        assert_eq!(decode_page_event(r#"{"signedOut":true}"#), Some(PageEvent::SignedOut));
        assert_eq!(
            decode_page_event(r#"{"signedIn":true,"playing":false}"#),
            Some(PageEvent::State(State { signed_in: true, playing: false, avatar: None }))
        );
        assert_eq!(decode_page_event(r#"{"playback":null}"#), Some(PageEvent::Playback(None)));
        assert_eq!(decode_page_event("not json"), None);
    }

    #[test]
    fn passes_on_only_what_the_app_shows() {
        let page = r##"{"answer":4,"library":{"items":[{"id":"library-playlists:p.1","kind":"playlist","name":"Road",
            "by":"","image":null,"color":"#2c2c2e","storefront":"tr","owner":"someone"}],"songs":[]},
            "musicUserToken":"secret"}"##;
        let Some(PageEvent::Answer(answer)) = decode_page_event(page) else { panic!("not an answer") };
        assert_eq!(
            answer_message(&answer),
            r##"{"id":4,"library":{"items":[{"by":"","color":"#2c2c2e","explicit":false,"id":"library-playlists:p.1","image":null,"kind":"playlist","live":false,"name":"Road","note":"","wide":null}],"songs":[],"sort":null,"sorts":[]},"type":"appleMusicAnswer"}"##
        );
    }

    #[test]
    fn passes_on_only_the_accounts_picture() {
        let picture = "https://is1-ssl.mzstatic.com/image/thumb/a/160x160bb.jpg";
        let Some(PageEvent::State(state)) =
            decode_page_event(&format!(r#"{{"signedIn":true,"playing":false,"avatar":"{picture}","name":"Someone"}}"#))
        else {
            panic!("not a state")
        };
        assert_eq!(state.avatar.as_deref(), Some(picture));
        let message = state_message(Some(&state), false);
        assert!(message.contains(picture) && !message.contains("Someone"), "{message}");
        for elsewhere in [
            "https://evil.example/a.jpg",
            "https://is1-ssl.mzstatic.com.evil.example/a.jpg",
            "http://is1-ssl.mzstatic.com/a.jpg",
        ] {
            let Some(PageEvent::State(state)) =
                decode_page_event(&format!(r#"{{"signedIn":true,"playing":false,"avatar":"{elsewhere}"}}"#))
            else {
                panic!("not a state")
            };
            assert_eq!(state.avatar, None, "{elsewhere}");
        }
        let Some(PageEvent::State(state)) =
            decode_page_event(&format!(r#"{{"signedIn":false,"playing":false,"avatar":"{picture}"}}"#))
        else {
            panic!("not a state")
        };
        assert_eq!(state.avatar, None, "signed out: no picture");
    }

    #[test]
    fn says_when_an_answer_doesnt_read() {
        let Some(PageEvent::Answer(answer)) = decode_page_event(r#"{"answer":5,"new":{"sections":"not a list"}}"#) else {
            panic!("not an answer")
        };
        assert_eq!(answer_message(&answer), r#"{"failed":true,"id":5,"type":"appleMusicAnswer"}"#);
    }

    #[test]
    fn passes_on_what_plays() {
        let page = r##"{"playback":{"track":{"id":"songs:499332705","name":"Şımarık","artist":"Tarkan","album":"Ölürüm Sana",
            "albumId":"albums:499332675","artistId":null,"image":null,"color":"#e0d8cd","duration":235.2,"explicit":false,
            "number":1,"favorite":true},"context":{"id":"albums:499332675","name":"Ölürüm Sana","kind":"album"},"playing":true,
            "position":12.5,"duration":90,"preview":true,"shuffle":false,"repeat":"all","volume":0.5,"next":[],
            "storefront":"tr"}}"##;
        let Some(PageEvent::Playback(Some(playback))) = decode_page_event(page) else { panic!("not a playback") };
        assert_eq!(playback.repeat, Repeat::All);
        assert!(playback.preview);
        let message = playback_message(Some(&playback));
        assert!(message.contains(r#""name":"Şımarık""#) && message.contains(r#""favorite":true"#));
        assert!(message.contains(r#""volume":0.5"#), "the volume passes: {message}");
        assert!(!message.contains("storefront"), "the account's storefront never passes: {message}");
    }

    #[test]
    #[ignore = "asks music.apple.com"]
    fn answers_a_songs_words() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // SAFETY: 在此測試自己的執行緒上初始化 COM 一次，先於任何使用。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data =
            std::path::PathBuf::from(std::env::var_os("WESTPLAY_APPLE_MUSIC_PROFILE").expect("a signed-in profile"));
        let stage = Stage::new(1280, 720).unwrap();
        let music = AppleMusic::start(&stage, 1280, 720, &user_data).unwrap();
        music.web_view.set_muted(true).unwrap();
        let ask = |id: u32, question: Question| -> Option<Box<Answer>> {
            music.command(&Command::Ask { id, question }).unwrap();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(40);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in music.take_reports() {
                    if let Report::Answer(answer) = report
                        && answer.answer == id
                    {
                        return Some(answer);
                    }
                }
            }
            None
        };
        let library = ask(1, Question::Library { shelf: Shelf::Songs, sort: None, folder: None, language: None })
            .and_then(|answer| answer.library)
            .expect("the Library's songs");
        let search =
            ask(2, Question::Search { query: "tarkan".into() }).and_then(|answer| answer.search).expect("a search");
        let ids: Vec<String> =
            library.songs.iter().take(3).chain(search.songs.iter().take(2)).map(|song| song.id.clone()).collect();
        let mut with_words = 0;
        for (n, id) in ids.iter().enumerate() {
            let lyrics = ask(10 + n as u32, Question::Lyrics { id: id.clone() })
                .and_then(|answer| answer.lyrics)
                .expect("an answer");
            let kind = id.split(':').next().unwrap_or_default();
            println!(
                "{kind}: synced {}, {} lines, {} writers",
                lyrics.synced,
                lyrics.lines.len(),
                lyrics.writers.len()
            );
            if !lyrics.lines.is_empty() {
                with_words += 1;
            }
        }
        assert!(with_words > 0, "none of {} songs had words", ids.len());
        music.close(&stage);
    }

    /// 邊界：歌詞識別碼與排序名稱的長度上限恰好通過、超出一格即剔除。
    #[test]
    fn sanitizes_at_the_length_boundaries() {
        let lyric = |id: String| match (Question::Lyrics { id }).sanitized() {
            Question::Lyrics { id } => id,
            other => panic!("{other:?}"),
        };
        assert_eq!(lyric(format!("songs:{}", "1".repeat(20))), format!("songs:{}", "1".repeat(20)));
        assert_eq!(lyric(format!("songs:{}", "1".repeat(21))), "");
        assert_eq!(lyric("songs:".into()), "");
        assert_eq!(lyric(format!("library-songs:{}", "a".repeat(64))), format!("library-songs:{}", "a".repeat(64)));
        assert_eq!(lyric(format!("library-songs:{}", "a".repeat(65))), "");
        let sort_of = |sort: String| match (Question::Library {
            shelf: Shelf::Songs,
            sort: Some(sort),
            folder: None,
            language: None,
        })
        .sanitized()
        {
            Question::Library { sort, .. } => sort,
            other => panic!("{other:?}"),
        };
        assert_eq!(sort_of("a".repeat(40)), Some("a".repeat(40)));
        assert_eq!(sort_of("a".repeat(41)), None);
        assert_eq!(sort_of(String::new()), None);
    }

    /// 邊界：頭像主機編號可為多位數字，但不可缺數字；未運行時狀態訊息欄位為 null。
    #[test]
    fn guards_the_avatar_host_and_empty_state() {
        assert!(on_apple_image_host("https://is12-ssl.mzstatic.com/a.jpg"));
        assert!(!on_apple_image_host("https://is-ssl.mzstatic.com/a.jpg"));
        assert!(!on_apple_image_host("https://is1-ssl.mzstatic.com"));
        assert_eq!(
            state_message(None, true),
            r#"{"avatar":null,"playing":null,"signedIn":null,"signingIn":true,"type":"appleMusic"}"#
        );
        assert_eq!(playback_message(None), r#"{"playback":null,"type":"appleMusicPlayback"}"#);
    }

    /// 邊界：緩慢播放的記錄附上步驟，快速的則不附；同編號問題重送時取代舊內容。
    #[test]
    fn reports_slow_steps_and_replaces_pending_questions() {
        let slow = Timing { action: "next", queued: 10, sounding: Some(3001), full: true, steps: "licence 9".into() };
        assert_eq!(
            slow.line(),
            "[apple music] next, a full song: ready in 10 ms, sound in 3001 ms (steps: licence 9)"
        );
        let at_limit = Timing { sounding: Some(3000), ..slow.clone() };
        assert_eq!(at_limit.line(), "[apple music] next, a full song: ready in 10 ms, sound in 3000 ms");
        let mut pending = PendingQuestions::default();
        pending.record(7, "old".into());
        pending.record(7, "new".into());
        assert_eq!(pending.snapshot(), vec!["new".to_string()]);
        pending.resolve(7);
        assert!(pending.snapshot().is_empty());
    }
}
