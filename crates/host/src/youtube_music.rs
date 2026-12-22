//! YouTube Music 後端：把 music.youtube.com 的網頁播放器放在獨立 WebView 內，
//! 隱藏在駕駛室頁面之下。駕駛室看到的是自家介面，真正播放與查資料的是頁面本身：
//! 注入頁面的腳本按網站原有方式查詢，並透過頁面的播放佇列與播放列操作。
//!
//! 這裏與 YouTube 共用同一個 WebView2 設定檔，登入狀態互通：任何一邊登入，
//! 另一邊同時生效；登出則清除設定檔 cookie，兩邊一併登出。登入使用 Google
//! 自己的頁面，在桌面視窗開啟。帳戶資料不經過主機保存或記錄，傳出的只有
//! 介面要顯示的內容、登入狀態，以及 Google 圖片主機上的帳戶頭像；頁面說的
//! 其他欄位一律在此丟棄。
//!
//! 聲音經駕駛室喇叭輸出，主機會把喇叭位置、駕駛者頭部位置與鏡頭位置告訴頁面。
//! 頁面原有的播放行為保持不變，本模組不擴大任何處理範圍。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;

use crate::signin::{self, Confirming, Progress, SignInWindow};
use crate::speakers::{self, Equalizer, Head, Speaker};
use crate::webview::{self, OffscreenWebView, PageSize, Stage};
use crate::youtube::{is_token, is_video_id, is_youtube_image, within};

// ---- 共用小工具：格式檢查、過濾與編碼 ----

// 識別碼只接受英文字母、數字、連字號與底線，長度亦有限制。
fn identifier_shape_ok(id: &str) -> bool {
    let length_ok = (1..=128).contains(&id.len());
    length_ok && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

// 頁面或播放的 params 是 token 形狀的字串，長度不可過大。
fn params_shape_ok(params: &str) -> bool {
    let length_ok = (1..=512).contains(&params.len());
    length_ok && is_token(params)
}

// 繼續載入的 token：可以沒有，但有就必須是非空的 token。
fn continuation_shape_ok(more: &Option<String>) -> bool {
    match more {
        None => true,
        Some(token) => !token.is_empty() && is_token(token),
    }
}

fn keep_continuation(more: Option<String>) -> Option<String> {
    match more {
        Some(token) if !token.is_empty() && is_token(&token) => Some(token),
        _ => None,
    }
}

// 心情按鈕的顏色只接受 #rrggbb 形狀。
fn colour_shape_ok(color: &str) -> bool {
    let length_and_hash_ok = color.len() == 7 && color.starts_with('#');
    length_and_hash_ok && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

// 通過檢查才保留，否則整項丟棄。
fn keep_valid<T>(value: Option<T>, valid: impl FnOnce(&T) -> bool) -> Option<T> {
    match value {
        Some(candidate) if valid(&candidate) => Some(candidate),
        _ => None,
    }
}

fn scrub_items(list: Vec<Item>) -> Vec<Item> {
    list.into_iter().map(Item::scrubbed).collect()
}

fn scrub_sections(list: Vec<Section>) -> Vec<Section> {
    list.into_iter().map(Section::scrubbed).collect()
}

fn scrub_chips(list: Vec<Chip>) -> Vec<Chip> {
    list.into_iter()
        .map(|mut chip| {
            chip.params = keep_valid(chip.params, |params| params_shape_ok(params));
            chip
        })
        .collect()
}

// 播放步驟只保留步驟種類與時間等基本字元，並限制長度。
fn clean_step_text(said: &str) -> String {
    let mut cleaned = String::new();
    let mut kept = 0usize;
    for ch in said.chars() {
        if kept >= 2400 {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, ' ' | ',' | '>' | '!' | ':') {
            cleaned.push(ch);
            kept += 1;
        }
    }
    cleaned
}

// 送往頁面的訊息一律編碼成 JSON 字串；編碼失敗時送空字串，與原有行為相同。
fn encode_note<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

// 問題失敗的答覆：只帶問題編號與失敗標記。
fn failed_answer(id: u32) -> Answer {
    Answer { answer: id, failed: true, ..Default::default() }
}

// 鏡頭在車外時，距離取至最接近的四分一米；不在車外時距離為零。
fn camera_note(outside: bool, distance: f32) -> (bool, f32) {
    (outside, if outside { (distance * 4.0).round() / 4.0 } else { 0.0 })
}

// ===== 一、對外協議：指令、問題與答覆 =====

/// YouTube Music 網頁播放器的首頁。
pub const HOME: &str = "https://music.youtube.com/";

/// 駕駛室頁面送來的指令，格式與介面約定一致。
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
    Language {
        code: String,
    },
    Play {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        watch: Option<Watch>,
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
        index: u32,
    },
    Like {
        video: String,
        like: Rating,
    },
    Save {
        playlist: String,
        on: bool,
    },
    Video {
        on: bool,
    },
    Queue {
        video: String,
        next: bool,
    },
    Show {
        x: f32,
        y: f32,
        width: u32,
        height: u32,
    },
    Hide,
}

impl Command {
    fn may_go_to_page(&self) -> bool {
        // 主機自己處理的指令不送往頁面：啟動、登入、登出，以及畫面顯示位置。
        if matches!(
            self,
            Command::Start | Command::SignIn | Command::SignOut | Command::Show { .. } | Command::Hide
        ) {
            return false;
        }
        match self {
            Command::Language { code } => crate::is_language_tag(code),
            Command::Play { watch } => watch.as_ref().is_none_or(Watch::shape_ok),
            Command::Like { video, .. } | Command::Queue { video, .. } => is_video_id(video),
            Command::Save { playlist, .. } => identifier_shape_ok(playlist),
            Command::Seek { seconds } => seconds.is_finite(),
            Command::Volume { percent } => percent.is_finite(),
            _ => true,
        }
    }
}

/// 開始播放的目標：歌曲、清單位置與 YouTube 給的 params。
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Watch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
}

impl Watch {
    fn shape_ok(&self) -> bool {
        let has_target = self.video.is_some() || self.playlist.is_some();
        let video_ok = self.video.as_deref().is_none_or(is_video_id);
        let playlist_ok = self.playlist.as_deref().is_none_or(identifier_shape_ok);
        let params_ok = self.params.as_deref().is_none_or(params_shape_ok);
        has_target && video_ok && playlist_ok && params_ok
    }
}

/// YouTube Music 的一個頁面，以 browseId 與 params 指定。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Browse {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<String>,
}

impl Browse {
    fn shape_ok(&self) -> bool {
        identifier_shape_ok(&self.id) && self.params.as_deref().is_none_or(params_shape_ok)
    }
}

/// 介面查詢 YouTube Music 的問題種類。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "ask", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Question {
    Home {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chip: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<String>,
    },
    Explore,
    Browse {
        page: Browse,
    },
    Search {
        query: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<String>,
    },
    Suggest {
        query: String,
    },
    Collection {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<String>,
    },
    Artist {
        id: String,
    },
    Library {
        shelf: Shelf,
    },
    Lyrics {
        video: String,
    },
    Related {
        video: String,
    },
}

impl Question {
    fn shape_ok(&self) -> bool {
        match self {
            Question::Home { chip, more } => {
                chip.as_deref().is_none_or(params_shape_ok) && continuation_shape_ok(more)
            }
            Question::Explore | Question::Library { .. } => true,
            Question::Browse { page } => page.shape_ok(),
            Question::Search { query, filter, more } => {
                (1..=200).contains(&query.chars().count())
                    && filter.as_deref().is_none_or(params_shape_ok)
                    && continuation_shape_ok(more)
            }
            Question::Suggest { query } => query.chars().count() <= 200,
            Question::Collection { id, more } => identifier_shape_ok(id) && continuation_shape_ok(more),
            Question::Artist { id } => identifier_shape_ok(id),
            Question::Lyrics { video } | Question::Related { video } => is_video_id(video),
        }
    }
}

/// 音樂庫裏面的一類清單。
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Shelf {
    Playlists,
    Songs,
    Albums,
    Artists,
    Subscriptions,
    History,
}

/// 重複播放模式。
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Repeat {
    Off,
    All,
    One,
}

/// 歌曲評價：喜歡、不喜歡或未評價。
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Rating {
    Like,
    Dislike,
    #[default]
    None,
}

/// 卡片或列表行的種類。
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Song,
    Video,
    Episode,
    Album,
    Playlist,
    Artist,
    Channel,
    Podcast,
    Mood,
}

/// 一張卡片或一行：標題、副標題、圖片、頁面與播放目標等。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub kind: Kind,
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browse: Option<Browse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play: Option<Watch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<Browse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<Browse>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub duration: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rank: String,
}

impl Item {
    fn scrubbed(mut self) -> Self {
        self.image = keep_valid(self.image, |url| is_youtube_image(url));
        self.browse = keep_valid(self.browse, Browse::shape_ok);
        self.play = keep_valid(self.play, Watch::shape_ok);
        self.video = keep_valid(self.video, |video| is_video_id(video));
        self.artist = keep_valid(self.artist, Browse::shape_ok);
        self.album = keep_valid(self.album, Browse::shape_ok);
        self.color = keep_valid(self.color, |color| colour_shape_ok(color));
        self
    }
}

/// 頁面區塊的排版方式。
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Style {
    Shelf,
    Columns,
    Songs,
    Moods,
    MoodRows,
    About,
}

/// 頁面的一個區塊：標題、內容與「更多」入口。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub strapline: String,
    pub style: Style,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<Browse>,
}

impl Section {
    fn scrubbed(mut self) -> Self {
        self.items = scrub_items(self.items);
        self.more = keep_valid(self.more, Browse::shape_ok);
        self
    }
}

/// 一個可選項目，例如首頁心情或搜尋分類。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Chip {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub selected: bool,
}

/// 首頁、探索、一般頁面或相關推薦的內容。
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(default)]
    pub chips: Vec<Chip>,
    #[serde(default)]
    pub sections: Vec<Section>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<String>,
}

impl Page {
    fn scrubbed(mut self) -> Self {
        self.background = keep_valid(self.background, |url| is_youtube_image(url));
        self.chips = scrub_chips(self.chips);
        self.sections = scrub_sections(self.sections);
        self.more = keep_continuation(self.more);
        self
    }
}

/// 專輯或播放清單頁面，連同歌曲列表。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    pub kind: Kind,
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub second: String,
    #[serde(default)]
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_page: Option<Browse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play: Option<Watch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shuffle: Option<Watch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio: Option<Watch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<bool>,
    #[serde(default)]
    pub tracks: Vec<Item>,
    #[serde(default)]
    pub sections: Vec<Section>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<String>,
}

impl Collection {
    fn scrubbed(mut self) -> Self {
        self.by_page = keep_valid(self.by_page, Browse::shape_ok);
        self.image = keep_valid(self.image, |url| is_youtube_image(url));
        self.play = keep_valid(self.play, Watch::shape_ok);
        self.shuffle = keep_valid(self.shuffle, Watch::shape_ok);
        self.radio = keep_valid(self.radio, Watch::shape_ok);
        self.playlist = keep_valid(self.playlist, |id| identifier_shape_ok(id));
        self.tracks = scrub_items(self.tracks);
        self.sections = scrub_sections(self.sections);
        self.more = keep_continuation(self.more);
        self
    }
}

/// 藝人頁面：名稱、介紹、圖片與各個區塊。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Artist {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default)]
    pub subscribers: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shuffle: Option<Watch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio: Option<Watch>,
    #[serde(default)]
    pub sections: Vec<Section>,
}

impl Artist {
    fn scrubbed(mut self) -> Self {
        self.image = keep_valid(self.image, |url| is_youtube_image(url));
        self.shuffle = keep_valid(self.shuffle, Watch::shape_ok);
        self.radio = keep_valid(self.radio, Watch::shape_ok);
        self.sections = scrub_sections(self.sections);
        self
    }
}

/// 搜尋結果：最佳配對、分類選項與其餘項目。
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Results {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<Item>,
    #[serde(default)]
    pub top_songs: Vec<Item>,
    #[serde(default)]
    pub chips: Vec<Chip>,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<String>,
}

impl Results {
    fn scrubbed(mut self) -> Self {
        self.top = self.top.map(Item::scrubbed);
        self.top_songs = scrub_items(self.top_songs);
        self.chips = scrub_chips(self.chips);
        self.items = scrub_items(self.items);
        self.more = keep_continuation(self.more);
        self
    }
}

/// 輸入中的搜尋建議。
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestions {
    #[serde(default)]
    pub texts: Vec<String>,
    #[serde(default)]
    pub items: Vec<Item>,
}

/// 歌詞內容與來源說明；沒有歌詞時為空。
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Lyrics {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub source: String,
}

/// 對介面問題的答覆，以問題編號對應；失敗時標記 failed。
#[derive(Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Answer {
    #[serde(rename(serialize = "id"))]
    pub answer: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explore: Option<Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browse: Option<Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<Results>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggest: Option<Suggestions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<Collection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<Artist>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<Lyrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related: Option<Page>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
}

impl Answer {
    fn scrubbed(mut self) -> Self {
        self.home = self.home.map(Page::scrubbed);
        self.explore = self.explore.map(Page::scrubbed);
        self.browse = self.browse.map(Page::scrubbed);
        self.search = self.search.map(Results::scrubbed);
        self.suggest = self.suggest.map(|mut suggestions| {
            suggestions.items = scrub_items(suggestions.items);
            suggestions
        });
        self.collection = self.collection.map(Collection::scrubbed);
        self.artist = self.artist.map(Artist::scrubbed);
        self.library = self.library.map(Page::scrubbed);
        self.related = self.related.map(Page::scrubbed);
        self
    }
}

/// 正在播放的歌曲資料。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub video: String,
    pub title: String,
    #[serde(default)]
    pub artists: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<Browse>,
    #[serde(default)]
    pub album: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_page: Option<Browse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default)]
    pub duration: f64,
    pub kind: Kind,
    #[serde(default)]
    pub like: Rating,
    #[serde(default)]
    pub has_video: bool,
}

impl Track {
    fn scrubbed(mut self) -> Option<Self> {
        if !is_video_id(&self.video) {
            return None;
        }
        self.artist = keep_valid(self.artist, Browse::shape_ok);
        self.album_page = keep_valid(self.album_page, Browse::shape_ok);
        self.image = keep_valid(self.image, |url| is_youtube_image(url));
        Some(self)
    }
}

/// 播放狀態：歌曲、進度、佇列、選項與音量等。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Playback {
    pub track: Track,
    pub playing: bool,
    #[serde(default)]
    pub loading: bool,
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
    pub video: bool,
    #[serde(default)]
    pub queue: Vec<Item>,
    #[serde(default)]
    pub start: u32,
    #[serde(default)]
    pub index: u32,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub ad: bool,
}

impl Playback {
    fn scrubbed(mut self) -> Option<Self> {
        self.track = self.track.scrubbed()?;
        self.queue = scrub_items(self.queue);
        Some(self)
    }
}

/// 頁面的登入與播放狀態，連同帳戶頭像。
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub signed_in: bool,
    pub playing: bool,
    #[serde(default)]
    pub avatar: Option<String>,
}

impl State {
    fn scrubbed(mut self) -> Self {
        // 頭像只在已登入時保留，而且必須來自 Google 的圖片主機。
        if !self.signed_in || !self.avatar.as_deref().is_some_and(is_youtube_image) {
            self.avatar = None;
        }
        self
    }
}

// ===== 二、回報與播放計時 =====

/// 主機向外回報的事件。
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

/// 一次播放操作所需的時間，只記錄時間與步驟種類。
#[derive(Clone, Debug, PartialEq)]
pub struct Timing {
    pub action: &'static str,
    pub queued: u64,
    pub sounding: Option<u64>,
    pub steps: String,
}

// 播放慢過這個時間，日誌會附上步驟。
const SLOW_PLAY_MS: u64 = 3000;

impl Timing {
    /// 計時的日誌行，例如 `[youtube music] next: ready in 120 ms, sound in 630 ms`。
    pub fn line(&self) -> String {
        let sound = match self.sounding {
            Some(ms) => format!("sound in {ms} ms"),
            None => "no sound in 20 s".to_string(),
        };
        // 只有慢的播放才附上步驟，方便日後查時間花在哪裏。
        let slow = self.sounding.is_none_or(|ms| ms > SLOW_PLAY_MS);
        let steps = if slow && !self.steps.is_empty() {
            format!(" (steps: {})", self.steps)
        } else {
            String::new()
        };
        format!("[youtube music] {}: ready in {} ms, {sound}{steps}", self.action, self.queued)
    }
}

// ===== 三、駕駛室狀態同步 =====

/// 主機告訴頁面的駕駛室狀態，駕駛室頁面不可自行送出。
#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(tag = "action", rename_all = "camelCase")]
enum CabNote {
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

/// 上次告訴頁面的駕駛室狀態，頁面重新載入後要再送一次。
#[derive(Debug, Default)]
struct LastTold {
    last_speakers: Option<Option<Vec<Speaker>>>,
    last_head: Option<Head>,
    last_camera: Option<(bool, f32)>,
    last_equalizer: Option<Equalizer>,
    last_spectrum: Option<bool>,
    replay_messages: [Option<String>; 5],
}

/// 已提出但未收到答覆的問題，只保留最近的一批。
#[derive(Debug, Default)]
struct PendingQuestions(BTreeMap<u32, String>);

impl PendingQuestions {
    const CAP: usize = 32;

    fn remember(&mut self, id: u32, sent: String) {
        self.0.insert(id, sent);
        while self.0.len() > Self::CAP {
            self.0.pop_first();
        }
    }

    fn forget(&mut self, id: u32) {
        self.0.remove(&id);
    }

    // 重新提問時按原本次序，由最舊的一條開始。
    fn replay_list(&self) -> Vec<String> {
        self.0.values().cloned().collect()
    }
}

// ===== 四、播放器主體 =====

/// YouTube Music 播放器主體，持有隱藏的 WebView 與相關狀態。
pub struct YouTubeMusic {
    page_view: OffscreenWebView,
    // 頁面尺寸，顯示畫面時不可超出這個範圍。
    frame_size: PageSize,
    sign_in_window: RefCell<Option<SignInWindow>>,
    // 登入視窗已完成，但頁面尚未確認登入狀態的期間。
    confirming_sign_in: Confirming,
    queued_reports: RefCell<Vec<Report>>,
    // 尚未收到答覆的問題；頁面重新載入後要逐條再問。
    pending_questions: RefCell<PendingQuestions>,
    // 駕駛室語言的訊息，頁面重新載入後要再送一次。
    language_note: RefCell<Option<String>>,
    // 上次告訴頁面的駕駛室狀態，見 `YouTubeMusic::cab`。
    last_told: RefCell<LastTold>,
}

impl YouTubeMusic {
    /// 在指定畫面範圍開啟隱藏的 YouTube Music 播放器，共用駕駛室的設定檔。
    pub fn start(stage: &Stage, width: u32, height: u32, user_data: &Path) -> Result<Self, webview::Error> {
        let page_view = OffscreenWebView::new(stage, width, height, user_data)?;
        // 日誌以 youtube music 標記，方便分辨來源。
        page_view.log_as("youtube music")?;
        page_view.show(false)?;
        stage.add(&page_view, false)?;

        // 先注入駕駛室聲音處理，再注入播放器腳本與同意頁面處理，次序不可調換。
        page_view.add_startup_script(concat!(
            include_str!("cab_sound.js"),
            "\n",
            include_str!("youtube_music.js"),
            "\n",
            include_str!("consent.js")
        ))?;
        // 處理同意頁面後才前往首頁，與原有啟動次序相同。
        crate::youtube::answer_consent(&page_view);
        page_view.navigate(HOME)?;
        Ok(Self {
            page_view,
            frame_size: stage.page_size(),
            sign_in_window: RefCell::new(None),
            confirming_sign_in: Confirming::default(),
            queued_reports: RefCell::new(Vec::new()),
            pending_questions: RefCell::default(),
            language_note: RefCell::new(None),
            last_told: RefCell::default(),
        })
    }

    /// 把喇叭、頭部、鏡頭、音調與頻譜需求告訴頁面，只在有變化時送出。
    pub fn cab(
        &self,
        speakers: Option<&[Speaker]>,
        head: Head,
        outside: bool,
        distance: f32,
        equalizer: Equalizer,
        spectrum: bool,
    ) -> windows::core::Result<()> {
        let mut last_told = self.last_told.borrow_mut();
        // 先送頭部位置：喇叭音量要按頭部所在位置計算。
        if last_told.last_head != Some(head) && head.is_sound() {
            last_told.last_head = Some(head);
            let note = encode_note(&CabNote::Head { head });
            last_told.replay_messages[1] = Some(note.clone());
            self.page_view.post_json(&note)?;
        }
        if last_told.last_speakers.as_ref().map(Option::as_deref) != Some(speakers) {
            let speakers = speakers.map(<[_]>::to_vec);
            last_told.last_speakers = Some(speakers.clone());
            let note = encode_note(&CabNote::Speakers { speakers });
            last_told.replay_messages[0] = Some(note.clone());
            self.page_view.post_json(&note)?;
        }
        let camera = camera_note(outside, distance);
        if last_told.last_camera != Some(camera) && camera.1.is_finite() {
            last_told.last_camera = Some(camera);
            let note = encode_note(&CabNote::Outside { on: camera.0, distance: camera.1 });
            last_told.replay_messages[2] = Some(note.clone());
            self.page_view.post_json(&note)?;
        }
        if last_told.last_equalizer != Some(equalizer) {
            last_told.last_equalizer = Some(equalizer);
            let note = encode_note(&CabNote::Equalizer { equalizer });
            last_told.replay_messages[3] = Some(note.clone());
            self.page_view.post_json(&note)?;
        }
        if last_told.last_spectrum != Some(spectrum) {
            last_told.last_spectrum = Some(spectrum);
            let note = encode_note(&CabNote::Spectrum { on: spectrum });
            last_told.replay_messages[4] = Some(note.clone());
            self.page_view.post_json(&note)?;
        }
        Ok(())
    }

    /// 處理駕駛室頁面送來的指令。
    pub fn command(&self, command: &Command) -> windows::core::Result<()> {
        match command {
            Command::SignIn => {
                self.bring_up_sign_in();
                Ok(())
            }
            // 整個頁面縮放進指定矩形顯示，不改變頁面本身的版面。
            Command::Show { x, y, width, height } => {
                let page = self.frame_size.get();
                let (x, y, width, height) = within(page, *x, *y, *width, *height);
                self.page_view.fit(page, x, y, width, height)?;
                self.page_view.show(true)
            }
            Command::Hide => self.page_view.show(false),
            // 清除共用設定檔的 cookie，YouTube 一併登出，然後重新載入頁面。
            Command::SignOut => {
                self.page_view.delete_cookies()?;
                self.reload()
            }
            Command::Ask { id, question } => {
                if !question.shape_ok() {
                    // 問題格式不合要求，立即回覆失敗，不讓介面一直等待。
                    self.queued_reports
                        .borrow_mut()
                        .push(Report::Answer(Box::new(failed_answer(*id))));
                    return Ok(());
                }
                let sent = encode_note(command);
                self.pending_questions.borrow_mut().remember(*id, sent.clone());
                self.page_view.post_json(&sent)
            }
            Command::Language { .. } if command.may_go_to_page() => {
                let sent = encode_note(command);
                *self.language_note.borrow_mut() = Some(sent.clone());
                self.page_view.post_json(&sent)
            }
            _ if command.may_go_to_page() => self.page_view.post_json(&encode_note(command)),
            _ => Ok(()),
        }
    }

    /// 重新載入頁面，例如登入狀態在另一邊改變之後。
    pub fn reload(&self) -> windows::core::Result<()> {
        self.page_view.navigate(HOME)
    }

    fn bring_up_sign_in(&self) {
        let mut window_slot = self.sign_in_window.borrow_mut();
        if let Some(existing) = window_slot.as_ref() {
            existing.bring_forward();
            return;
        }
        match SignInWindow::open(self.page_view.environment(), &signin::YOUTUBE_MUSIC) {
            Ok(opened) => {
                *window_slot = Some(opened);
                self.queued_reports.borrow_mut().push(Report::SignInWindow(true));
            }
            Err(e) => crate::startup::mark(&format!("host: the YouTube Music sign-in window couldn't open: {e}")),
        }
    }

    /// 取走自上次呼叫以來累積的回報，連同登入視窗的開關狀態。
    pub fn take_reports(&self) -> Vec<Report> {
        let mut reports = std::mem::take(&mut *self.queued_reports.borrow_mut());
        self.drain_sign_in_window(&mut reports);
        for raw in self.page_view.take_page_messages() {
            if let Some(bars) = speakers::read_spectrum(&raw) {
                reports.push(Report::Spectrum(bars));
                continue;
            }
            match decode_page_note(&raw) {
                Some(PageNote::TimingNote(timing)) => reports.push(Report::Timing(timing)),
                Some(PageNote::Loaded) => self.replay_after_load(),
                Some(PageNote::StateNote(state)) => reports.push(Report::State(state)),
                Some(PageNote::AnswerNote(answer)) => {
                    self.pending_questions.borrow_mut().forget(answer.answer);
                    reports.push(Report::Answer(answer));
                }
                Some(PageNote::PlaybackNote(playback)) => reports.push(Report::Playback(playback)),
                None => {}
            }
        }
        if self.confirming_sign_in.ended(latest_signed_in(&reports)) {
            reports.push(Report::Confirming(false));
        }
        reports
    }

    // 登入視窗關閉或完成登入時，補上相應回報；完成登入後重新載入頁面。
    fn drain_sign_in_window(&self, reports: &mut Vec<Report>) {
        let progress = self.sign_in_window.borrow().as_ref().map(SignInWindow::progress);
        if let Some(progress @ (Progress::SignedIn | Progress::Closed)) = progress {
            self.sign_in_window.borrow_mut().take();
            reports.push(Report::SignInWindow(false));
            if progress == Progress::SignedIn {
                let _ = self.reload();
                self.confirming_sign_in.start();
                reports.push(Report::Confirming(true));
            }
        }
    }

    // 頁面重新載入後，補送語言、駕駛室狀態，以及載入期間錯過的問題。
    fn replay_after_load(&self) {
        if let Some(language) = self.language_note.borrow().as_deref() {
            let _ = self.page_view.post_json(language);
        }
        for note in self.last_told.borrow().replay_messages.iter().flatten() {
            let _ = self.page_view.post_json(note);
        }
        for sent in self.pending_questions.borrow().replay_list() {
            let _ = self.page_view.post_json(&sent);
        }
    }

    /// WebView 自上次呼叫以來是否失敗。
    pub fn failed(&self) -> bool {
        self.page_view.take_failure().is_some()
    }

    /// 把 WebView 移出畫面，之後隨物件釋放而關閉。
    pub fn close(self, stage: &Stage) {
        let _ = stage.remove(&self.page_view);
    }
}

// ===== 五、頁面訊息解碼 =====

/// 頁面送回主機的訊息種類。
#[derive(Debug, PartialEq)]
enum PageNote {
    // 頁面已重新載入並準備就緒。
    Loaded,
    TimingNote(Timing),
    StateNote(State),
    AnswerNote(Box<Answer>),
    PlaybackNote(Option<Box<Playback>>),
}

fn decode_page_note(raw: &str) -> Option<PageNote> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    if value.get("ready").and_then(serde_json::Value::as_bool) == Some(true) {
        return Some(PageNote::Loaded);
    }
    if let Some(timing) = value.get("timing") {
        return timing_note(timing);
    }
    if value.get("answer").is_some() {
        return answer_note(&value);
    }
    if let Some(playback) = value.get("playback") {
        return playback_note(playback);
    }
    serde_json::from_value::<State>(value).ok().map(|state| PageNote::StateNote(state.scrubbed()))
}

// 播放計時：動作名稱只接受已知幾種，其餘一律當作一般播放。
fn timing_note(timing: &serde_json::Value) -> Option<PageNote> {
    Some(PageNote::TimingNote(Timing {
        action: timing_action_name(timing.get("action").and_then(serde_json::Value::as_str)),
        queued: timing.get("queued")?.as_u64()?,
        sounding: timing.get("sounding").and_then(serde_json::Value::as_u64),
        steps: clean_step_text(timing.get("steps").and_then(serde_json::Value::as_str).unwrap_or("")),
    }))
}

fn timing_action_name(name: Option<&str>) -> &'static str {
    match name {
        Some("next") => "next",
        Some("previous") => "previous",
        Some("jump") => "jump",
        Some("shuffle") => "shuffle",
        _ => "play",
    }
}

// 問題答覆：讀不懂的答覆也回覆失敗，不讓介面一直等待。
fn answer_note(value: &serde_json::Value) -> Option<PageNote> {
    match serde_json::from_value::<Answer>(value.clone()) {
        Ok(answer) => Some(PageNote::AnswerNote(Box::new(answer.scrubbed()))),
        Err(_) => {
            let id = value.get("answer").and_then(serde_json::Value::as_u64)?;
            Some(PageNote::AnswerNote(Box::new(failed_answer(u32::try_from(id).ok()?))))
        }
    }
}

fn playback_note(playback: &serde_json::Value) -> Option<PageNote> {
    if playback.is_null() {
        return Some(PageNote::PlaybackNote(None));
    }
    serde_json::from_value::<Playback>(playback.clone())
        .ok()
        .and_then(Playback::scrubbed)
        .map(|found| PageNote::PlaybackNote(Some(Box::new(found))))
}

// 一批回報裏面，最近一次說明的登入狀態。
fn latest_signed_in(reports: &[Report]) -> Option<bool> {
    reports.iter().rev().find_map(|report| match report {
        Report::State(state) => Some(state.signed_in),
        _ => None,
    })
}

// ===== 六、送往駕駛室頁面的訊息 =====

/// 送往駕駛室頁面的登入狀態訊息，未運行時欄位為 null。
pub fn state_message(state: Option<&State>, signing_in: bool) -> String {
    serde_json::json!({
        "type": "youtubeMusic",
        "signedIn": state.map(|state| state.signed_in),
        "playing": state.map(|state| state.playing),
        "signingIn": signing_in,
        "avatar": state.and_then(|state| state.avatar.as_deref()),
    })
    .to_string()
}

/// 送往駕駛室頁面的問題答覆訊息。
pub fn answer_message(answer: &Answer) -> String {
    let mut payload = serde_json::to_value(answer).unwrap_or_default();
    payload["type"] = "youtubeMusicAnswer".into();
    payload.to_string()
}

/// 送往駕駛室頁面的播放狀態訊息，沒有播放時為 null。
pub fn playback_message(playback: Option<&Playback>) -> String {
    serde_json::json!({ "type": "youtubeMusicPlayback", "playback": playback }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    // 駕駛室頁面的指令可以正確讀入。
    #[test]
    fn reads_the_cabin_pages_commands() {
        let ask: Command =
            serde_json::from_str(r#"{"action":"ask","id":3,"question":{"ask":"library","shelf":"albums"}}"#).unwrap();
        assert_eq!(ask, Command::Ask { id: 3, question: Question::Library { shelf: Shelf::Albums } });
        assert_eq!(
            serde_json::from_str::<Command>(r#"{"action":"ask","id":4,"question":{"ask":"explore"}}"#).unwrap(),
            Command::Ask { id: 4, question: Question::Explore }
        );
        let play: Command = serde_json::from_str(
            r#"{"action":"play","watch":{"video":"aQ6TGi2m88A","playlist":"RDAMVMaQ6TGi2m88A","params":"wAEB"}}"#,
        )
        .unwrap();
        assert_eq!(
            play,
            Command::Play {
                watch: Some(Watch {
                    video: Some("aQ6TGi2m88A".into()),
                    playlist: Some("RDAMVMaQ6TGi2m88A".into()),
                    params: Some("wAEB".into()),
                    index: None,
                })
            }
        );
        assert_eq!(serde_json::from_str::<Command>(r#"{"action":"play"}"#).unwrap(), Command::Play { watch: None });
        assert_eq!(
            serde_json::from_str::<Command>(r#"{"action":"like","video":"aQ6TGi2m88A","like":"dislike"}"#).unwrap(),
            Command::Like { video: "aQ6TGi2m88A".into(), like: Rating::Dislike }
        );
        assert_eq!(
            serde_json::from_str::<Command>(r#"{"action":"repeat","mode":"one"}"#).unwrap(),
            Command::Repeat { mode: Repeat::One }
        );
        let queue: Command = serde_json::from_str(r#"{"action":"queue","video":"aQ6TGi2m88A","next":true}"#).unwrap();
        assert_eq!(queue, Command::Queue { video: "aQ6TGi2m88A".into(), next: true });
        assert!(queue.may_go_to_page());
        assert!(!Command::Queue { video: "not a video".into(), next: false }.may_go_to_page());
        assert!(serde_json::from_str::<Command>(r#"{"action":"explode"}"#).is_err());
    }

    // 只有形狀正確的識別碼、params 與 token 才會送往頁面。
    #[test]
    fn passes_the_page_only_what_is_sound() {
        let watch = |video: &str, playlist: &str, params: &str| Command::Play {
            watch: Some(Watch {
                video: Some(video.into()),
                playlist: Some(playlist.into()),
                params: Some(params.into()),
                index: Some(3),
            }),
        };
        assert!(watch("aQ6TGi2m88A", "OLAK5uy_lztoHXVL7K8hxR11HHrPoTToI82sTq8bs", "wAEB8gECKAE%3D").may_go_to_page());
        assert!(!watch("aQ6TGi2m88A/../x", "OLAK5uy", "wAEB").may_go_to_page());
        assert!(!watch("aQ6TGi2m88A", "PL\"x", "wAEB").may_go_to_page());
        assert!(!watch("aQ6TGi2m88A", "PL1", "a b").may_go_to_page());
        assert!(!Command::Play { watch: Some(Watch::default()) }.may_go_to_page());
        assert!(Command::Play { watch: None }.may_go_to_page());
        assert!(Command::Language { code: "tr".into() }.may_go_to_page());
        assert!(Command::Language { code: "pt-PT".into() }.may_go_to_page());
        assert!(!Command::Language { code: "tr&x=1".into() }.may_go_to_page());
        assert!(!Command::SignIn.may_go_to_page() && !Command::SignOut.may_go_to_page() && !Command::Start.may_go_to_page());

        assert!(!Command::Show { x: 0.0, y: 0.0, width: 10, height: 10 }.may_go_to_page() && !Command::Hide.may_go_to_page());

        let browse = |id: &str, params: Option<&str>| {
            Question::Browse { page: Browse { id: id.into(), params: params.map(Into::into) } }.shape_ok()
        };
        assert!(browse("FEmusic_moods_and_genres_category", Some("ggMPOg1uX1JOQWZFeDByc2Jm")));
        assert!(browse("VLPL8BVGIGDrLq5BhO7l_vKl581Q-qoKEGbd", None));
        assert!(!browse("../me", None));
        assert!(!browse("FEmusic_home", Some("x y")));
        assert!(Question::Search { query: "tarkan".into(), filter: None, more: None }.shape_ok());
        assert!(!Question::Search { query: String::new(), filter: None, more: None }.shape_ok());
        assert!(!Question::Search { query: "x".repeat(201), filter: None, more: None }.shape_ok());
        assert!(!Question::Lyrics { video: "short".into() }.shape_ok());
        assert!(!Question::Collection { id: "MPREb_jaQYKnBAjG4".into(), more: Some("<script>".into()) }.shape_ok());
    }

    // 指令送往頁面時，寫法與介面送來時一致。
    #[test]
    fn writes_the_page_its_commands_as_the_app_sent_them() {
        let ask =
            Command::Ask { id: 9, question: Question::Search { query: "tarkan".into(), filter: None, more: None } };
        assert_eq!(
            serde_json::to_string(&ask).unwrap(),
            r#"{"action":"ask","id":9,"question":{"ask":"search","query":"tarkan"}}"#
        );
        assert_eq!(
            serde_json::to_string(&Command::Ask {
                id: 2,
                question: Question::Browse { page: Browse { id: "FEmusic_charts".into(), params: None } }
            })
            .unwrap(),
            r#"{"action":"ask","id":2,"question":{"ask":"browse","page":{"id":"FEmusic_charts"}}}"#
        );
    }

    // 頁面答覆只保留要顯示的欄位，其餘丟棄。
    #[test]
    fn reads_only_whats_shown_of_the_pages_answers() {
        let message = r##"{"answer":5,"home":{"background":"https://lh3.googleusercontent.com/bg=w1280","chips":[{"label":"Relax","params":"ggMPOg1u"},{"label":"x","params":"a b"}],
            "sections":[{"title":"Quick picks","style":"columns","items":[
              {"kind":"song","title":"Kayıp Kalp","subtitle":"BLOK3","image":"https://lh3.googleusercontent.com/a=w120",
               "play":{"video":"A7ShtPRP2Mc","playlist":"RDAMVMA7ShtPRP2Mc","params":"wAEB"},"video":"A7ShtPRP2Mc",
               "artist":{"id":"UCZpmeLoLLb3vmxgscRyLPgw"},"duration":"2:34","extra":"<img>"},
              {"kind":"mood","title":"Chill","image":"https://evil.example/x.png","color":"#ff00aa",
               "browse":{"id":"FEmusic_moods_and_genres_category","params":"ggMPOg1u"}},
              {"kind":"album","title":"X","color":"red","browse":{"id":"../x"}}]}],"more":"4qmFsgK"}}"##;
        let Some(PageNote::AnswerNote(answer)) = decode_page_note(message) else { panic!("an answer") };
        let home = answer.home.as_ref().unwrap();
        assert_eq!(home.chips[0].params.as_deref(), Some("ggMPOg1u"));
        assert_eq!(home.chips[1].params, None);
        let items = &home.sections[0].items;
        assert_eq!(items[0].image.as_deref(), Some("https://lh3.googleusercontent.com/a=w120"));
        assert_eq!(items[0].play.as_ref().and_then(|w| w.video.as_deref()), Some("A7ShtPRP2Mc"));
        assert_eq!(items[1].image, None);
        assert_eq!(items[1].color.as_deref(), Some("#ff00aa"));
        assert_eq!(items[2].color, None);
        assert_eq!(items[2].browse, None);
        assert_eq!(home.more.as_deref(), Some("4qmFsgK"));
        assert_eq!(home.background.as_deref(), Some("https://lh3.googleusercontent.com/bg=w1280"));
        let Some(PageNote::AnswerNote(elsewhere)) =
            decode_page_note(r#"{"answer":7,"home":{"background":"https://evil.example/bg.png","sections":[]}}"#)
        else {
            panic!("an answer")
        };
        assert_eq!(elsewhere.home.unwrap().background, None);

        assert!(!answer_message(&answer).contains("extra"));

        let Some(PageNote::AnswerNote(failed)) = decode_page_note(r#"{"answer":6,"home":{"sections":"no"}}"#) else {
            panic!("an answer")
        };
        assert!(failed.failed && failed.answer == 6);
    }

    // 播放狀態可以正確讀入。
    #[test]
    fn reads_what_plays() {
        let message = r#"{"playback":{"track":{"video":"aQ6TGi2m88A","title":"Çok Güzel Gülüyorsun","artists":"BLOK3 & Poizi",
            "image":"https://i.ytimg.com/vi/x/hq.jpg","duration":241,"kind":"song","like":"like","hasVideo":false},
            "playing":true,"loading":false,"position":12.5,"duration":241,"shuffle":false,"repeat":"off","volume":0.5,
            "video":false,"queue":[{"kind":"song","title":"Next","video":"A7ShtPRP2Mc"}],"index":0,"from":"Mix","ad":false}}"#;
        let Some(PageNote::PlaybackNote(Some(playback))) = decode_page_note(message) else { panic!("a playback") };
        assert_eq!(playback.track.like, Rating::Like);
        assert_eq!(playback.queue.len(), 1);
        assert_eq!(decode_page_note(r#"{"playback":null}"#), Some(PageNote::PlaybackNote(None)));

        assert_eq!(
            decode_page_note(
                r#"{"playback":{"track":{"video":"x","title":"t","kind":"song"},"playing":true,"repeat":"off"}}"#
            ),
            None
        );
    }

    // 帳戶只讀登入狀態與頭像。
    #[test]
    fn reads_the_account_as_only_signed_in_and_its_picture() {
        let read = |message: &str| match decode_page_note(message) {
            Some(PageNote::StateNote(state)) => state,
            other => panic!("a state, not {other:?}"),
        };
        let state = read(r#"{"signedIn":true,"playing":false,"avatar":"https://yt3.ggpht.com/me=s88","name":"x"}"#);
        assert_eq!(state.avatar.as_deref(), Some("https://yt3.ggpht.com/me=s88"));
        assert_eq!(read(r#"{"signedIn":true,"playing":false,"avatar":"https://evil.example/me"}"#).avatar, None);
        assert_eq!(read(r#"{"signedIn":false,"playing":false,"avatar":"https://yt3.ggpht.com/me"}"#).avatar, None);
        assert_eq!(
            state_message(Some(&state), false),
            r#"{"avatar":"https://yt3.ggpht.com/me=s88","playing":false,"signedIn":true,"signingIn":false,"type":"youtubeMusic"}"#
        );
    }

    // 日誌只記錄時間與步驟種類。
    #[test]
    fn logs_only_times_and_kinds_of_steps() {
        let Some(PageNote::TimingNote(timing)) = decode_page_note(
            r#"{"timing":{"action":"next","queued":120,"sounding":4200,"steps":"player> 10, player 400, <b>x</b>"}}"#,
        ) else {
            panic!("a timing")
        };
        assert_eq!(
            timing.line(),
            "[youtube music] next: ready in 120 ms, sound in 4200 ms (steps: player> 10, player 400, b>xb>)"
        );
        let quick = Timing { action: "play", queued: 50, sounding: Some(600), steps: "x 1".into() };
        assert_eq!(quick.line(), "[youtube music] play: ready in 50 ms, sound in 600 ms");
    }

    // 告訴頁面的駕駛室狀態寫法正確。
    #[test]
    fn tells_the_page_the_cab() {
        assert_eq!(
            serde_json::to_string(&CabNote::Speakers { speakers: None }).unwrap(),
            r#"{"action":"speakers","speakers":null}"#
        );
        assert_eq!(
            serde_json::to_string(&CabNote::Outside { on: true, distance: 6.25 }).unwrap(),
            r#"{"action":"outside","on":true,"distance":6.25}"#
        );

        assert!(serde_json::from_str::<Command>(r#"{"action":"speakers","speakers":null}"#).is_err());
    }

    // 未答覆的問題只保留最近的一批。
    #[test]
    fn holds_questions_until_answered_the_latest_only() {
        let mut pending = PendingQuestions::default();
        for id in 0..40 {
            pending.remember(id, format!("q{id}"));
        }
        pending.forget(39);
        let replayed = pending.replay_list();
        assert_eq!(replayed.len(), 31);
        assert_eq!(replayed[0], "q8");
    }

    // 把答覆濃縮成一行，方便實機測試時查看。
    fn answer_summary(answer: &Answer) -> String {
        let shelf_text = |page: &Page| {
            page.sections
                .iter()
                .map(|s| {
                    let first = s.items.first().map_or(String::new(), |i| format!(" {:?}:{}", i.kind, i.title));
                    format!("[{:?} '{}' x{}{}]", s.style, s.title, s.items.len(), first)
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        if answer.failed {
            return "FAILED".into();
        }
        if let Some(page) = answer.home.as_ref().or(answer.explore.as_ref()).or(answer.browse.as_ref()) {
            return format!(
                "chips {} more {} background {} {}",
                page.chips.len(),
                page.more.is_some(),
                page.background.is_some(),
                shelf_text(page)
            );
        }
        if let Some(page) = answer.related.as_ref().or(answer.library.as_ref()) {
            return shelf_text(page);
        }
        if let Some(found) = &answer.search {
            let top = found.top.as_ref().map_or("-".into(), |t| format!("{:?}:{}", t.kind, t.title));
            let kinds: Vec<String> = found.items.iter().take(8).map(|i| format!("{:?}", i.kind)).collect();
            return format!(
                "top {top} (+{} songs), chips {}, {} items {kinds:?}, more {}",
                found.top_songs.len(),
                found.chips.len(),
                found.items.len(),
                found.more.is_some()
            );
        }
        if let Some(found) = &answer.suggest {
            return format!("{} texts, {} items", found.texts.len(), found.items.len());
        }
        if let Some(c) = &answer.collection {
            return format!(
                "{:?} '{}' | {} | {} | by '{}' | play {} shuffle {} radio {} | {} tracks (first {:?}) more {} | {}",
                c.kind,
                c.title,
                c.subtitle,
                c.second,
                c.by,
                c.play.is_some(),
                c.shuffle.is_some(),
                c.radio.is_some(),
                c.tracks.len(),
                c.tracks.first().map(|t| (&t.title, &t.duration, &t.rank, t.play.is_some())),
                c.more.is_some(),
                c.sections.len()
            );
        }
        if let Some(a) = &answer.artist {
            return format!(
                "'{}' subs '{}' image {} shuffle {} radio {} | {}",
                a.name,
                a.subscribers,
                a.image.is_some(),
                a.shuffle.is_some(),
                a.radio.is_some(),
                a.sections
                    .iter()
                    .map(|s| format!("[{:?} '{}' x{}]", s.style, s.title, s.items.len()))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        if let Some(l) = &answer.lyrics {
            return format!("{} chars, source '{}'", l.text.chars().count(), l.source);
        }
        "nothing".into()
    }

    // 實機測試：播放 YouTube 會先顯示警告的歌曲，需要網絡與 WebView2。
    #[test]
    #[ignore = "plays a song from music.youtube.com"]
    fn plays_a_song_youtube_warns_about() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let video = std::env::var("WESTPLAY_YOUTUBE_WARNED").unwrap_or_else(|_| "kzOXY8Kj_xc".to_owned());
        let profile_dir = std::env::temp_dir().join(format!("westplay-youtube-music-warned-{}", std::process::id()));
        let stage = Stage::new(1280, 720).unwrap();
        let music_player = YouTubeMusic::start(&stage, 1280, 720, &profile_dir).unwrap();
        music_player.page_view.set_muted(true).unwrap();

        type Said = (bool, bool, f64, String);
        let mut last: Option<Said> = None;
        let mut ready = false;

        let mut pump = |seconds: f64, until: &dyn Fn(&Said, bool) -> bool| -> bool {
            let from = std::time::Instant::now();
            while from.elapsed().as_secs_f64() < seconds {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in music_player.take_reports() {
                    match report {
                        Report::Playback(Some(p)) => {
                            let now = (p.playing, p.loading, p.position, p.track.video.clone());
                            if last.as_ref() != Some(&now) {
                                println!("{:>6.1} s: {now:?}", from.elapsed().as_secs_f32());
                            }
                            last = Some(now);
                        }

                        Report::State(_) => ready = true,
                        _ => {}
                    }
                }
                if until(&last.clone().unwrap_or_default(), ready) {
                    return true;
                }
            }
            false
        };

        let started = std::time::Instant::now();
        assert!(pump(90.0, &|_, ready| ready), "the page not ready in 90 s");
        println!("ready after {:.1} s", started.elapsed().as_secs_f32());
        let watch = Watch { video: Some(video.clone()), ..Default::default() };
        let asked = std::time::Instant::now();
        music_player.command(&Command::Play { watch: Some(watch) }).unwrap();

        pump(40.0, &|(playing, _, position, track), _| *playing && *position > 3.0 && *track == video);
        println!("after {:.1} s: {last:?}", asked.elapsed().as_secs_f32());
        let page = music_player
            .page_view
            .evaluate(
                r#"(() => {
                  const v = document.querySelector('video')
                  const p = document.getElementById('movie_player')
                  const r = p?.getPlayerResponse?.()?.playabilityStatus
                  return { url: location.href, title: document.title, time: v?.currentTime, paused: v?.paused,
                    ready: v?.readyState, network: v?.networkState,
                    error: v?.error?.code ?? null, state: p?.getPlayerState?.(), status: r?.status, reason: r?.reason }
                })()"#,
            )
            .unwrap();

        println!("the page: {page}");
        drop(music_player);
        let _ = std::fs::remove_dir_all(&profile_dir);
        assert!(
            last.as_ref().is_some_and(|(playing, _, position, track)| *playing && *position > 3.0 && *track == video),
            "not playing 3 s in within 40 s: {last:?}"
        );
    }

    // 實機測試：音樂影片畫面填滿指定矩形。
    #[test]
    #[ignore = "plays a music video from music.youtube.com"]
    fn a_music_videos_picture_fills_its_rectangle() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let profile_dir = std::env::temp_dir().join(format!("westplay-youtube-music-picture-{}", std::process::id()));
        let stage = Stage::new(1280, 720).unwrap();
        let music_player = YouTubeMusic::start(&stage, 1280, 720, &profile_dir).unwrap();
        music_player.page_view.set_muted(true).unwrap();
        let mut playing_video = false;
        let mut pump = |seconds: f64| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in music_player.take_reports() {
                    if let Report::Playback(Some(p)) = report {
                        playing_video |= p.playing && p.track.has_video;
                    }
                }
            }
        };
        pump(8.0);
        let watch = Watch { video: Some("dQw4w9WgXcQ".into()), ..Default::default() };
        music_player.command(&Command::Play { watch: Some(watch) }).unwrap();
        pump(8.0);
        music_player.command(&Command::Video { on: true }).unwrap();
        pump(6.0);

        music_player.command(&Command::Show { x: 300.0, y: 160.0, width: 460, height: 259 }).unwrap();
        pump(3.0);
        let measured = music_player
            .page_view
            .evaluate(
                r#"(() => {
                  const box = (e) => e && (({ x, y, width, height }) => ({ x, y, width, height }))(e.getBoundingClientRect())
                  const video = document.querySelector('video.html5-main-video') ?? document.querySelector('video')
                  const moved = []
                  for (let e = document.querySelector('#movie_player'); e; e = e.parentElement) {
                    const s = getComputedStyle(e)
                    if (s.transform !== 'none' || s.translate !== 'none' || s.scale !== 'none' || s.zoom !== '1')
                      moved.push(`${e.tagName.toLowerCase()}${e.id ? '#' + e.id : ''} ${s.transform} ${s.translate} ${s.scale} ${s.zoom}`)
                  }
                  return {
                    page: { width: innerWidth, height: innerHeight },
                    player: box(document.querySelector('#movie_player')),
                    container: box(document.querySelector('#movie_player .html5-video-container')),
                    video: box(video),
                    videoSize: video && { width: video.videoWidth, height: video.videoHeight },
                    videoStyle: video && video.getAttribute('style'),
                    movedAncestors: moved,
                  }
                })()"#,
            )
            .unwrap();
        println!("playing a video: {playing_video}\n{measured}");
        if let Some(folder) = std::env::var_os("WESTPLAY_CAPTURE") {
            let path = std::path::PathBuf::from(folder).join("youtube-music-video.png");
            music_player.page_view.capture_png(&path).unwrap();
            println!("photographed: {}", path.display());
        }
        drop(music_player);
        let _ = std::fs::remove_dir_all(&profile_dir);
    }

    // 實機測試：隱藏播放器回答問題並完成一連串播放操作。
    #[test]
    #[ignore = "plays from music.youtube.com"]
    fn answers_and_plays_in_the_hidden_web_player() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let profile_dir = std::env::temp_dir().join(format!("westplay-youtube-music-{}", std::process::id()));
        let stage = Stage::new(1280, 720).unwrap();
        let music_player = YouTubeMusic::start(&stage, 1280, 720, &profile_dir).unwrap();

        music_player.page_view.set_muted(true).unwrap();
        let started = std::time::Instant::now();
        let mut answers: BTreeMap<u32, Box<Answer>> = BTreeMap::new();
        let mut said: Vec<(f64, Playback)> = Vec::new();
        let mut timings: Vec<Timing> = Vec::new();
        let mut ready = false;
        let pump = |seconds: f64,
                    answers: &mut BTreeMap<u32, Box<Answer>>,
                    said: &mut Vec<(f64, Playback)>,
                    timings: &mut Vec<Timing>,
                    ready: &mut bool| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in music_player.take_reports() {
                    let at = started.elapsed().as_secs_f64();
                    match report {
                        Report::State(state) => {
                            *ready = true;
                            println!("  {at:6.2} s: state signed in {} playing {}", state.signed_in, state.playing);
                        }
                        Report::Answer(answer) => {
                            answers.insert(answer.answer, answer);
                        }
                        Report::Timing(timing) => {
                            println!("  {at:6.2} s: {} [steps: {}]", timing.line(), timing.steps);
                            timings.push(timing);
                        }
                        Report::Playback(Some(p)) => {
                            println!(
                                "  {at:6.2} s: '{}' ({:?}, video {}) playing={} loading={} at {:.2}/{:.0} s shuffle={} repeat={:?} queue {}+{} index {} from '{}' ad={} like {:?} volume {:?}",
                                p.track.title,
                                p.track.kind,
                                p.track.has_video,
                                p.playing,
                                p.loading,
                                p.position,
                                p.duration,
                                p.shuffle,
                                p.repeat,
                                p.start,
                                p.queue.len(),
                                p.index,
                                p.from,
                                p.ad,
                                p.track.like,
                                p.volume
                            );
                            said.push((at, *p));
                        }
                        Report::Playback(None) => println!("  {at:6.2} s: nothing plays"),
                        _ => {}
                    }
                }
            }
        };
        for _ in 0..40 {
            pump(1.0, &mut answers, &mut said, &mut timings, &mut ready);
            if ready {
                break;
            }
        }
        assert!(ready, "the web player said nothing");
        let mut next_id = 1;
        let mut ask = |question: Question,
                       answers: &mut BTreeMap<u32, Box<Answer>>,
                       said: &mut Vec<(f64, Playback)>,
                       timings: &mut Vec<Timing>,
                       ready: &mut bool| {
            let id = next_id;
            next_id += 1;
            let shown = format!("{question:?}");
            music_player.command(&Command::Ask { id, question }).unwrap();
            for _ in 0..100 {
                pump(0.1, answers, said, timings, ready);
                if answers.contains_key(&id) {
                    break;
                }
            }
            let answer = answers.remove(&id).unwrap_or_else(|| panic!("no answer to {shown}"));
            println!("{shown}\n    => {}", answer_summary(&answer));
            answer
        };
        let home = ask(Question::Home { chip: None, more: None }, &mut answers, &mut said, &mut timings, &mut ready);
        let page = home.home.clone().expect("Home");
        if let Some(chip) = page.chips.first().and_then(|c| c.params.clone()) {
            ask(Question::Home { chip: Some(chip), more: None }, &mut answers, &mut said, &mut timings, &mut ready);
        }
        if let Some(more) = page.more.clone() {
            ask(Question::Home { chip: None, more: Some(more) }, &mut answers, &mut said, &mut timings, &mut ready);
        }
        let explore =
            ask(Question::Explore, &mut answers, &mut said, &mut timings, &mut ready).explore.expect("Explore");
        let moods = explore.sections.iter().flat_map(|s| &s.items).filter_map(|i| i.browse.clone());
        for page in moods.take(2) {
            ask(Question::Browse { page }, &mut answers, &mut said, &mut timings, &mut ready);
        }
        let search = ask(
            Question::Search { query: "tarkan".into(), filter: None, more: None },
            &mut answers,
            &mut said,
            &mut timings,
            &mut ready,
        )
        .search
        .expect("a search");
        if let Some(filter) = search.chips.iter().find_map(|c| c.params.clone()) {
            let songs = ask(
                Question::Search { query: "tarkan".into(), filter: Some(filter.clone()), more: None },
                &mut answers,
                &mut said,
                &mut timings,
                &mut ready,
            );
            if let Some(more) = songs.search.and_then(|s| s.more) {
                ask(
                    Question::Search { query: "tarkan".into(), filter: Some(filter), more: Some(more) },
                    &mut answers,
                    &mut said,
                    &mut timings,
                    &mut ready,
                );
            }
        }
        ask(Question::Suggest { query: "tark".into() }, &mut answers, &mut said, &mut timings, &mut ready);
        let album = search.items.iter().find(|i| i.kind == Kind::Album).and_then(|i| i.browse.clone());
        let album = album.map(|b| {
            ask(Question::Collection { id: b.id, more: None }, &mut answers, &mut said, &mut timings, &mut ready)
        });
        let playlist = search.items.iter().find(|i| i.kind == Kind::Playlist).and_then(|i| i.browse.clone());
        let mut long = None;
        if let Some(b) = playlist {
            let found = ask(
                Question::Collection { id: b.id.clone(), more: None },
                &mut answers,
                &mut said,
                &mut timings,
                &mut ready,
            );
            long = found.collection.as_ref().and_then(|c| c.tracks.get(2).and_then(|t| t.play.clone()));
            if let Some(more) = found.collection.and_then(|c| c.more) {
                ask(
                    Question::Collection { id: b.id, more: Some(more) },
                    &mut answers,
                    &mut said,
                    &mut timings,
                    &mut ready,
                );
            }
        }
        let artist = search.top.as_ref().filter(|t| t.kind == Kind::Artist).and_then(|t| t.browse.clone());
        if let Some(b) = artist {
            ask(Question::Artist { id: b.id }, &mut answers, &mut said, &mut timings, &mut ready);
        }
        let song = search.items.iter().find(|i| i.kind == Kind::Song).cloned().expect("a song found");
        let video = song.video.clone().expect("its id");
        ask(Question::Lyrics { video: video.clone() }, &mut answers, &mut said, &mut timings, &mut ready);
        ask(Question::Related { video: video.clone() }, &mut answers, &mut said, &mut timings, &mut ready);
        ask(Question::Library { shelf: Shelf::Playlists }, &mut answers, &mut said, &mut timings, &mut ready);

        music_player.command(&Command::Volume { percent: 2.0 }).unwrap();
        let watch = long
            .or_else(|| album.and_then(|a| a.collection).and_then(|c| c.tracks.first().and_then(|t| t.play.clone())))
            .or(song.play.clone())
            .expect("something to play");

        type Said = [(f64, Playback)];
        let mut act = |name: &str, command: &dyn Fn(&Said) -> Command, seconds: f64| {
            println!("{name}");
            let from = said.len();
            music_player.command(&command(&said)).unwrap();
            pump(seconds, &mut answers, &mut said, &mut timings, &mut ready);
            from
        };
        let played = act("play", &|_| Command::Play { watch: Some(watch.clone()) }, 12.0);
        let nexted = act("next", &|_| Command::Next, 10.0);
        let previous = act("previous", &|_| Command::Previous, 10.0);
        act("pause", &|_| Command::Pause, 2.0);
        act("play on", &|_| Command::Play { watch: None }, 4.0);
        act("seek", &|_| Command::Seek { seconds: 60.0 }, 3.0);
        let repeated_all = act("repeat all", &|_| Command::Repeat { mode: Repeat::All }, 2.5);
        let repeated_one = act("repeat one", &|_| Command::Repeat { mode: Repeat::One }, 2.5);
        let repeated_off = act("repeat off", &|_| Command::Repeat { mode: Repeat::Off }, 2.5);
        let shuffled = act("shuffle on", &|_| Command::Shuffle { on: true }, 2.0);
        act("shuffle off", &|_| Command::Shuffle { on: false }, 2.0);
        let two_on = |said: &Said| Command::Jump { index: said.last().map_or(0, |(_, p)| p.index) + 2 };
        let jumped = act("jump two on", &two_on, 10.0);
        let queued = act("play next", &|_| Command::Queue { video: video.clone(), next: true }, 2.0);
        act("pause", &|_| Command::Pause, 1.0);
        music_player.close(&stage);
        let _ = std::fs::remove_dir_all(&profile_dir);

        for (name, from) in [("play", played), ("next", nexted), ("previous", previous), ("jump", jumped)] {
            let paused = said[from..].iter().take_while(|(_, p)| p.loading || !p.playing).any(|(_, p)| !p.playing);
            let reports: Vec<_> = said[from..].iter().map(|(_, p)| (p.playing, p.loading)).take(6).collect();
            assert!(!paused, "{name} said paused on the way: {reports:?}");
        }
        assert!(timings.iter().any(|t| t.action == "play" && t.sounding.is_some()), "never sounded: {timings:?}");
        assert!(said.iter().all(|(_, p)| !p.ad), "an ad played");

        for (asked, from, to) in [
            (Repeat::All, repeated_all, repeated_one),
            (Repeat::One, repeated_one, repeated_off),
            (Repeat::Off, repeated_off, shuffled),
        ] {
            let ended = said[..to].last().map(|(_, p)| p.repeat);
            assert_eq!(ended, Some(asked), "repeat asked {asked:?}: {:?}", &said[from..to]);
        }

        let after = said[queued..]
            .last()
            .map(|(_, p)| p.queue.get((p.index + 1 - p.start) as usize).and_then(|i| i.video.clone()));
        assert_eq!(after, Some(Some(video.clone())), "play next didn't queue it");

        let volumes: Vec<_> = said[played..].iter().filter_map(|(_, p)| p.volume).collect();
        assert!(volumes.iter().all(|v| (v - 0.02).abs() < 0.005), "the volume didn't hold: {volumes:?}");
    }

    #[test]
    fn identifier_and_params_boundaries() {
        assert!(!identifier_shape_ok(""));
        assert!(identifier_shape_ok(&"a".repeat(128)));
        assert!(!identifier_shape_ok(&"a".repeat(129)));
        assert!(!identifier_shape_ok("a/b"));
        assert!(identifier_shape_ok("VLPL-abc_123"));
        assert!(!params_shape_ok(""));
        assert!(!params_shape_ok(&"a".repeat(513)));
        assert!(colour_shape_ok("#00aF9c"));
        assert!(!colour_shape_ok("#00aF9"));
        assert!(!colour_shape_ok("00aF9c"));
        assert_eq!(keep_continuation(Some("4qmFsgK".into())), Some("4qmFsgK".into()));
        assert_eq!(keep_continuation(Some(String::new())), None);
        assert_eq!(keep_continuation(None), None);
        assert!(!continuation_shape_ok(&Some(String::new())));
        assert!(continuation_shape_ok(&None));
    }

    #[test]
    fn step_text_is_cleaned_and_capped() {
        assert_eq!(clean_step_text("player> 10, <b>"), "player> 10, b>");
        assert_eq!(clean_step_text(&"a".repeat(3000)).chars().count(), 2400);
    }

    #[test]
    fn timing_line_covers_slow_and_silent_plays() {
        let silent = Timing { action: "next", queued: 10, sounding: None, steps: "player 1".into() };
        assert_eq!(
            silent.line(),
            "[youtube music] next: ready in 10 ms, no sound in 20 s (steps: player 1)"
        );
        let slow = Timing { action: "play", queued: 10, sounding: Some(3001), steps: String::new() };
        assert_eq!(slow.line(), "[youtube music] play: ready in 10 ms, sound in 3001 ms");
    }

    #[test]
    fn page_notes_default_unknown_timing_action_to_play() {
        assert_eq!(decode_page_note(r#"{"ready":true}"#), Some(PageNote::Loaded));
        let Some(PageNote::TimingNote(timing)) =
            decode_page_note(r#"{"timing":{"action":"mystery","queued":5}}"#)
        else {
            panic!("a timing")
        };
        assert_eq!(timing.action, "play");
        assert_eq!(timing.sounding, None);
        assert_eq!(decode_page_note(r#"{"timing":{"action":"next"}}"#), None);
        assert_eq!(decode_page_note("not json"), None);
    }

    #[test]
    fn pending_questions_keep_only_the_latest() {
        let mut pending = PendingQuestions::default();
        for id in 0..32 {
            pending.remember(id, format!("q{id}"));
        }
        assert_eq!(pending.replay_list().len(), 32);
        pending.remember(32, "q32".into());
        let replayed = pending.replay_list();
        assert_eq!(replayed.len(), 32);
        assert_eq!(replayed[0], "q1");
        pending.forget(32);
        assert_eq!(pending.replay_list().len(), 31);
    }

    #[test]
    fn camera_distance_is_rounded_to_quarter_metres() {
        assert_eq!(camera_note(true, 6.13), (true, 6.25));
        assert_eq!(camera_note(false, 6.13), (false, 0.0));
    }

    #[test]
    fn failed_answers_carry_only_the_id() {
        let answer = failed_answer(42);
        assert!(answer.failed && answer.answer == 42 && answer.home.is_none());
    }
}
