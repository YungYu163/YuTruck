//! YouTube 後端：把真正的 youtube.com 放在一個隱藏的專屬 WebView 裏當播放引擎，
//! 駕駛室頁面只看到自家的搜尋、列表與播放控制，影片畫面則疊在頁面預留的位置之下。
//! 頁面注入腳本（`youtube.js`，在 youtube.com 自家腳本之前執行）負責藏起 YouTube
//! 介面並維持原有的無廣告播放行為；本模組只負責指令下達、狀態回收與資料過濾，
//! 不新增登入方式，也不擴大原有行為。
//!
//! 啟動時先開 YouTube 首頁、不帶影片：之後每段影片都由 YouTube 自家播放器向它
//! 索取，請求的寫法令 YouTube 不播廣告、也不為未播的廣告扣住影片（見
//! `youtube.js`）。此 WebView 與駕駛室頁面共用同一份 WebView2 設定檔，因此在
//! 駕駛室登入的帳戶在這裏同樣有效。
//!
//! 搜尋結果、搜尋建議、影片的「接下來播放」，以及已登入玩家的首頁與訂閱動態，
//! 都以 YouTube 網站自家的方式向它查詢；回覆先在頁面端裁剪，再在這裏只保留
//! 允許的欄位、純文字與來自 YouTube 自家圖片主機的圖片（見 [`Answer`]）。
//!
//! 登入在桌面視窗裏的 Google 自家頁面完成（signin.rs），使用同一份設定檔。
//! 本程式對帳戶一無所知：只知道 YouTube 頁面是否已登入、以及要顯示的頭像
//! （見 [`Account`]），兩者都不保存。

use std::cell::RefCell;
use std::ops::RangeInclusive;
use std::path::Path;

use crate::signin::{self, Confirming, Progress, SignInWindow};
use crate::speakers::{self, Equalizer, Head, Speaker};
use crate::webview::{self, OffscreenWebView, PageSize, Stage};

/// 駕駛室頁面向 YouTube 播放器或 YouTube 本身提出的要求
/// （對應 ui/src/shared/host.ts 的 `youtube`）。
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum Command {
    Load {
        video: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start: Option<f64>,
    },
    Play,
    Pause,
    Seek {
        seconds: f64,
    },
    Volume {
        percent: u8,
    },
    Captions {
        track: Option<String>,
    },
    Quality {
        quality: String,
    },
    Rate {
        rate: f32,
    },
    AudioTrack {
        id: String,
    },
    StableVolume {
        on: bool,
    },
    VoiceBoost {
        on: bool,
    },
    Speakers {
        speakers: Option<Vec<Speaker>>,
    },
    Head {
        #[serde(flatten)]
        head: Head,
    },
    Outside {
        on: bool,
        #[serde(default)]
        distance: f32,
    },
    Equalizer {
        #[serde(flatten)]
        equalizer: Equalizer,
    },
    Spectrum {
        on: bool,
    },
    Show {
        x: f32,
        y: f32,
        width: u32,
        height: u32,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        crop: bool,
    },
    Crop {
        on: bool,
    },
    Hide,
    Close,
    Language {
        code: String,
    },
    Search {
        id: u32,
        query: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<SearchFilter>,
    },
    Playlist {
        id: u32,
        playlist: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<String>,
    },
    Channel {
        id: u32,
        channel: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<String>,
    },
    Suggest {
        id: u32,
        query: String,
    },
    Related {
        id: u32,
        video: String,
    },
    Feed {
        id: u32,
        which: Feed,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<String>,
    },
    Subscribe {
        id: u32,
        channel: String,
        on: bool,
    },
    SignIn,
    SignOut,
}

/// 搜尋時除了全部結果之外，還可以只找甚麼。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchFilter {
    Channels,
    Playlists,
}

/// 已登入玩家的一種動態來源。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Feed {
    Home,
    Subscriptions,
}

/// 文字長度是否在可接受範圍（以字元計，不是以位元組計）。
fn text_fits(text: &str) -> bool {
    text.chars().count() <= 200
}

/// 續頁權杖可有可無；若有，必須是合法權杖形狀。
fn continuation_ok(more: Option<&str>) -> bool {
    more.is_none_or(is_token)
}

impl Command {
    /// 這道指令是否可交給 YouTube 頁面：識別碼形狀正確、文字長度合理、
    /// 數值落在允許範圍之內。不合格的指令會被靜默丟棄，不會送進頁面。
    fn acceptable(&self) -> bool {
        match self {
            Command::Load { video, .. } | Command::Related { video, .. } => is_video_id(video),
            Command::Language { code } => crate::is_language_tag(code),
            Command::Search { query, more, .. } => text_fits(query) && continuation_ok(more.as_deref()),
            Command::Feed { more, .. } => continuation_ok(more.as_deref()),
            Command::Channel { channel, more, .. } => {
                looks_like_channel_id(channel) && continuation_ok(more.as_deref())
            }
            Command::Subscribe { channel, .. } => looks_like_channel_id(channel),
            Command::Playlist { playlist, more, .. } => {
                looks_like_playlist_id(playlist) && continuation_ok(more.as_deref())
            }
            Command::Captions { track } => track.as_deref().is_none_or(looks_like_track_id),
            Command::Quality { quality } => quality == "auto" || QUALITY_LADDER.contains(&quality.as_str()),
            Command::Speakers { speakers } => speakers.as_deref().is_none_or(speakers::are_sound),
            Command::Rate { rate } => rate.is_finite() && (0.25..=2.0).contains(rate),
            Command::AudioTrack { id } => looks_like_audio_track_id(id),
            Command::Head { head } => head.is_sound(),
            Command::Outside { distance, .. } => distance.is_finite() && (0.0..10_000.0).contains(distance),
            Command::Equalizer { equalizer } => equalizer.clamped() == *equalizer,
            Command::Suggest { query, .. } => !query.trim().is_empty() && text_fits(query),
            _ => true,
        }
    }
}

/// 播放器目前如何播放，轉交駕駛室頁面時只保留這些欄位。訊息來自
/// youtube.com 頁面本身，因此其餘內容一概不轉交。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct State {
    pub video: Option<String>,
    pub title: String,
    pub author: String,
    pub live: bool,
    pub state: i32,
    pub time: f64,
    pub duration: f64,
    pub volume: f64,
    pub ad: bool,
    #[serde(default)]
    pub captions: Vec<CaptionTrack>,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub qualities: Vec<QualityLevel>,
    #[serde(default)]
    pub quality: String,
    #[serde(default, rename = "qualityLabel")]
    pub quality_label: String,
    #[serde(default)]
    pub rates: Vec<f32>,
    #[serde(default)]
    pub rate: f32,
    #[serde(default, rename = "audioTracks")]
    pub audio_tracks: Vec<AudioTrack>,
    #[serde(default, rename = "audioTrack")]
    pub audio_track: Option<String>,
    #[serde(default, rename = "stableVolume")]
    pub stable_volume: Option<bool>,
    #[serde(default, rename = "voiceBoost")]
    pub voice_boost: Option<bool>,
    #[serde(default, rename = "cabLevel", skip_serializing_if = "Option::is_none")]
    pub cab_level: Option<[f32; 3]>,
    #[serde(default, skip_serializing)]
    pub diag: Option<Diagnosis>,
    #[serde(default, skip_serializing)]
    pub picture: Option<String>,
}

/// 影片尚未開始播放的原因，由 YouTube 頁面讀出後寫入日誌：YouTube 的
/// 可播放狀態（`OK`、`UNPLAYABLE`、`LOGIN_REQUIRED` 等）與其原因、播放器
/// 最後的錯誤碼、請求的寫法（第幾種、共幾種）與被扣住的次數，以及影片
/// 元素的就緒／網絡狀態、媒體錯誤、已緩衝秒數與已解碼幀數。
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Diagnosis {
    pub playability: Option<String>,
    pub reason: Option<String>,
    pub error: Option<i32>,
    pub way: u32,
    pub ways: u32,
    pub holds: u32,
    pub ready: i32,
    pub network: i32,
    pub media_error: Option<i32>,
    pub buffered: f64,
    pub frames: u64,
}

/// 把可選文字壓成一行：去掉控制字元，再截到上限字元數。
fn plain_optional(text: &mut Option<String>, limit: usize) {
    if let Some(inner) = text {
        inner.retain(|ch| !ch.is_control());
        trim_chars(inner, limit);
    }
}

impl Diagnosis {
    /// 文字欄位只留一行可讀內容（它們來自 youtube.com 頁面）。
    fn cleaned(mut self) -> Self {
        plain_optional(&mut self.playability, 32);
        plain_optional(&mut self.reason, 80);
        if !self.buffered.is_finite() {
            self.buffered = 0.0;
        }
        self
    }
}

/// 可選錯誤碼的日誌寫法：沒有就寫 `none`。
fn code_or_none(code: Option<i32>) -> String {
    code.map_or("none".to_owned(), |value| value.to_string())
}

impl std::fmt::Display for Diagnosis {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let held = if self.holds == 1 {
            "once".to_owned()
        } else {
            format!("{} times", self.holds)
        };
        write!(
            f,
            "playability {} ({}), player error {}, way {} of {}, held back {held}; ",
            self.playability.as_deref().unwrap_or("?"),
            self.reason.as_deref().unwrap_or("no reason"),
            code_or_none(self.error),
            self.way,
            self.ways,
        )?;
        write!(
            f,
            "video element ready {} network {}, media error {}, {:.1} s buffered, {} frames decoded",
            self.ready,
            self.network,
            code_or_none(self.media_error),
            self.buffered,
            self.frames
        )
    }
}

/// 一條字幕軌：YouTube 給它的識別碼與名稱。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct CaptionTrack {
    pub track: String,
    pub name: String,
}

/// 一條音軌：播放器的識別碼、YouTube 的名稱，以及是否為原聲。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct AudioTrack {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub original: bool,
}

/// 一種畫質：YouTube 的名稱（例如 `hd1080`）與顯示標籤（例如「1080p60」）。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct QualityLevel {
    pub quality: String,
    #[serde(default)]
    pub label: String,
}

/// YouTube 的畫質階梯，由最低到最高。
const QUALITY_LADDER: [&str; 10] =
    ["tiny", "small", "medium", "large", "hd720", "hd1080", "hd1440", "hd2160", "hd2880", "highres"];

impl State {
    /// 只保留可展示的內容：真實存在的軌道識別碼與畫質、截短的文字、
    /// 落在合理範圍的數值。其餘一律丟棄或回復預設。
    fn cleaned(mut self) -> Self {
        self.clean_captions();
        self.clean_qualities();
        self.clean_rates();
        self.clean_audio_tracks();
        self.cab_level = self
            .cab_level
            .filter(|levels| levels.iter().all(|value| value.is_finite()))
            .map(|[left, right, limited]| [left.clamp(0.0, 1.0), right.clamp(0.0, 1.0), limited.clamp(-60.0, 0.0)]);
        self.diag = self.diag.map(Diagnosis::cleaned);
        if let Some(picture) = &mut self.picture {
            picture.retain(|ch| !ch.is_control());
            trim_chars(picture, 300);
        }
        self
    }

    fn clean_captions(&mut self) {
        self.captions.retain(|track| looks_like_track_id(&track.track));
        self.captions.truncate(100);
        for track in &mut self.captions {
            trim_chars(&mut track.name, 80);
        }
        if self.caption.as_deref().is_some_and(|track| !looks_like_track_id(track)) {
            self.caption = None;
        }
    }

    fn clean_qualities(&mut self) {
        self.qualities.retain(|level| QUALITY_LADDER.contains(&level.quality.as_str()));
        self.qualities.truncate(QUALITY_LADDER.len());
        for level in &mut self.qualities {
            trim_chars(&mut level.label, 20);
        }
        if !QUALITY_LADDER.contains(&self.quality.as_str()) {
            self.quality = "auto".into();
        }
        trim_chars(&mut self.quality_label, 20);
    }

    fn clean_rates(&mut self) {
        self.rates.retain(|rate| rate.is_finite() && (0.0625..=16.0).contains(rate));
        self.rates.truncate(16);
        if !(self.rate.is_finite() && (0.0625..=16.0).contains(&self.rate)) {
            self.rate = 1.0;
        }
    }

    fn clean_audio_tracks(&mut self) {
        self.audio_tracks.retain(|track| looks_like_audio_track_id(&track.id));
        self.audio_tracks.truncate(64);
        for track in &mut self.audio_tracks {
            trim_chars(&mut track.name, 80);
        }
        if self.audio_track.as_deref().is_some_and(|id| !looks_like_audio_track_id(id)) {
            self.audio_track = None;
        }
    }
}

/// 把文字截到最多 `limit` 個字元（在字元邊界截斷，不切碎多位元組字元）。
fn trim_chars(text: &mut String, limit: usize) {
    if let Some((byte_at, _)) = text.char_indices().nth(limit) {
        text.truncate(byte_at);
    }
}

/// 預先回答 YouTube 的 cookie 同意頁（歐盟、英國與瑞士的「繼續使用
/// YouTube 前」頁面會取代 YouTube 本身，隱藏的播放器無法自行通過）：
/// 按它的「全部拒絕」作答（`SOCS` 為 `CAE=`，與 NewPipe 的做法相同）。
/// 設定檔裏已有的選擇會保留；`CAA…` 是 YouTube 的「尚未作答」（yt-dlp
/// 亦如此解讀），不算選擇。YouTube Music 用的是同一個 cookie。
pub fn answer_consent(view: &OffscreenWebView) {
    let choice_already_made = |socs: &str| !socs.starts_with("CAA");
    if let Err(error) =
        view.set_cookie_unless("https://www.youtube.com/", ".youtube.com", "SOCS", "CAE=", choice_already_made)
    {
        log!("YouTube's cookie consent not answered: {error}");
    }
}

/// YouTube 頁面說了甚麼（播放狀態、查詢答案、是否已登入），或登入視窗
/// 是否開啟。
#[derive(Debug, PartialEq)]
pub enum Report {
    State(Box<State>),
    Answer(Box<Answer>),
    Account(Account),
    SignInWindow(bool),
    Confirming(bool),
    Spectrum(Vec<u8>),
}

/// YouTube 對駕駛室頁面第 `answer` 號問題的答案：影片（及續頁權杖）或
/// 搜尋建議；YouTube 沒有回答時 `failed` 為真。只轉交這些欄位（訊息
/// 來自 youtube.com 頁面），過濾見本型別的清理方法。
#[derive(Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Answer {
    #[serde(rename(serialize = "id"))]
    pub answer: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub videos: Option<Vec<Video>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestions: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<Vec<Channel>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Channel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlists: Option<Vec<Playlist>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist: Option<Playlist>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
}

/// YouTube 應用裏的一個頻道：識別碼、名稱、圖片，以及 YouTube 自家的
/// 文字（例如「@LofiGirl」、訂閱者數與影片數）。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Channel {
    pub channel: String,
    pub name: String,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub banner: Option<String>,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub subscribers: String,
    #[serde(default)]
    pub videos: String,
    #[serde(default)]
    pub subscribed: Option<bool>,
}


/// YouTube 應用裏的一個播放清單：識別碼、標題、所屬頻道、封面與
/// YouTube 自家的文字；在搜尋結果中，`after` 表示它之前有多少段影片。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Playlist {
    pub playlist: String,
    pub title: String,
    #[serde(default)]
    pub channel: String,
    #[serde(default, rename = "channelId", skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    #[serde(default)]
    pub count: String,
    #[serde(default)]
    pub views: String,
    #[serde(default)]
    pub after: u32,
}


/// YouTube 應用列出的一段影片。文字是 YouTube 以所要求語言給出的
/// （例如觀看次數與上載時間）；直播影片的 `duration` 為空。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Video {
    pub video: String,
    pub title: String,
    pub channel: String,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    #[serde(default)]
    pub duration: String,
    #[serde(default)]
    pub views: String,
    #[serde(default)]
    pub age: String,
    #[serde(default)]
    pub live: bool,
    #[serde(default, rename = "channelId", skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
}

/// 圖片若不是來自 YouTube 自家圖片主機，就丟掉。
fn drop_foreign_image(image: &mut Option<String>) {
    if image.as_deref().is_some_and(|url| !is_youtube_image(url)) {
        *image = None;
    }
}

/// 頻道識別碼若形狀不對，就丟掉。
fn drop_bad_channel_id(channel_id: &mut Option<String>) {
    if channel_id.as_deref().is_some_and(|id| !looks_like_channel_id(id)) {
        *channel_id = None;
    }
}

fn clean_video_entry(video: &mut Video) {
    trim_chars(&mut video.title, 200);
    trim_chars(&mut video.channel, 100);
    for text in [&mut video.duration, &mut video.views, &mut video.age] {
        trim_chars(text, 40);
    }
    for image in [&mut video.avatar, &mut video.thumbnail] {
        drop_foreign_image(image);
    }
    drop_bad_channel_id(&mut video.channel_id);
}

fn clean_channel_entry(channel: &mut Channel) {
    trim_chars(&mut channel.name, 100);
    for text in [&mut channel.handle, &mut channel.subscribers, &mut channel.videos] {
        trim_chars(text, 60);
    }
    for image in [&mut channel.avatar, &mut channel.banner] {
        drop_foreign_image(image);
    }
}

fn clean_playlist_entry(playlist: &mut Playlist) {
    trim_chars(&mut playlist.title, 200);
    trim_chars(&mut playlist.channel, 100);
    for text in [&mut playlist.count, &mut playlist.views] {
        trim_chars(text, 40);
    }
    drop_foreign_image(&mut playlist.thumbnail);
    drop_bad_channel_id(&mut playlist.channel_id);
}

impl Answer {
    /// 只保留可展示的答案：識別碼真實的影片、截短的文字、只來自
    /// YouTube 圖片主機的圖片、數量不超過一頁。
    fn cleaned(mut self) -> Self {
        if let Some(videos) = &mut self.videos {
            videos.retain(|video| is_video_id(&video.video));
            // 播放清單頁一次列出一百段。
            videos.truncate(100);
            for video in videos {
                clean_video_entry(video);
            }
        }
        if let Some(channels) = &mut self.channels {
            channels.retain(|channel| looks_like_channel_id(&channel.channel));
            channels.truncate(20);
            channels.iter_mut().for_each(clean_channel_entry);
        }
        if self.channel.as_ref().is_some_and(|channel| !looks_like_channel_id(&channel.channel)) {
            self.channel = None;
        }
        if let Some(channel) = &mut self.channel {
            clean_channel_entry(channel);
        }
        if let Some(playlists) = &mut self.playlists {
            playlists.retain(|playlist| looks_like_playlist_id(&playlist.playlist));
            playlists.truncate(20);
            playlists.iter_mut().for_each(clean_playlist_entry);
        }
        if self.playlist.as_ref().is_some_and(|playlist| !looks_like_playlist_id(&playlist.playlist)) {
            self.playlist = None;
        }
        if let Some(playlist) = &mut self.playlist {
            clean_playlist_entry(playlist);
        }
        if let Some(suggestions) = &mut self.suggestions {
            suggestions.truncate(15);
            for suggestion in suggestions {
                trim_chars(suggestion, 200);
            }
        }
        if self.more.as_deref().is_some_and(|more| !is_token(more)) {
            self.more = None;
        }
        self
    }
}

/// 圖片是否在 YouTube 自家的圖片主機上（縮圖、頻道頭像；玩家頭像則
/// 在 Google 的主機上）。
pub(crate) fn is_youtube_image(url: &str) -> bool {
    const IMAGE_HOSTS: [&str; 5] = [
        "https://i.ytimg.com/",
        "https://i9.ytimg.com/",
        "https://yt3.ggpht.com/",
        "https://yt3.googleusercontent.com/",
        "https://lh3.googleusercontent.com/",
    ];
    IMAGE_HOSTS.iter().any(|host| url.starts_with(host))
}

/// 識別碼形狀檢查：長度落在範圍內，且每個位元組都是英文字母、數字，
/// 或 `extra` 列出的符號之一。
fn identifier_shape(id: &str, lengths: RangeInclusive<usize>, extra: &[u8]) -> bool {
    lengths.contains(&id.len())
        && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || extra.contains(&byte))
}

/// YouTube 頻道識別碼：`UC` 開頭，共 24 個字母、數字、`-` 或 `_`。
fn looks_like_channel_id(id: &str) -> bool {
    id.starts_with("UC") && identifier_shape(id, 24..=24, b"-_")
}

/// YouTube 播放清單識別碼（`PL…`、`OLAK5uy_…`、`WL` 等）：字母、數字、
/// `-` 與 `_`，長度合理。
fn looks_like_playlist_id(id: &str) -> bool {
    identifier_shape(id, 2..=64, b"-_")
}

/// 播放器給音軌的識別碼（格式編號加一段 base64，以分號分隔）。
fn looks_like_audio_track_id(id: &str) -> bool {
    identifier_shape(id, 1..=200, b";-_=+/.")
}

/// YouTube 給字幕軌的識別碼（`.en`、`a.en`、`.en.nP7-2PuUl7o` 等）：
/// 字母、數字與 `.-_`。
fn looks_like_track_id(id: &str) -> bool {
    identifier_shape(id, 1..=64, b".-_")
}

/// YouTube 的續頁權杖：字母、數字與少數符號，長度合理。
pub(crate) fn is_token(token: &str) -> bool {
    identifier_shape(token, 0..=4096, b"-_=%")
}

/// YouTube 頁面是否已登入，以及要顯示的玩家頭像（來自 Google 的圖片
/// 主機）。帳戶的其餘資料一概不問、不留。
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub signed_in: bool,
    #[serde(default)]
    pub avatar: Option<String>,
}

impl Account {
    fn cleaned(mut self) -> Self {
        if !self.signed_in {
            self.avatar = None;
        } else {
            drop_foreign_image(&mut self.avatar);
        }
        self
    }
}

/// 上次告訴頁面的駕駛室狀態：貨車（它有哪些揚聲器）、駕駛員頭部位置、
/// 鏡頭是否在駕駛室外及距離、音調，以及是否需要頻譜。
type CabSnapshot =
    (Option<Option<Vec<Speaker>>>, Option<Head>, Option<(bool, f32)>, Option<Equalizer>, Option<bool>);

pub struct YouTube {
    page_view: OffscreenWebView,
    /// 頁面大小，影片畫面保持在它之內。
    frame_size: PageSize,
    queue: RefCell<PageQueue>,
    /// 登入視窗開啟期間放在這裏。
    sign_in_window: RefCell<Option<SignInWindow>>,
    /// 登入視窗以已登入狀態關閉後，直到頁面確認已登入為止。
    awaiting_confirmation: Confirming,
    /// 主機自家的報告，留待下一次 `take_reports`。
    queued_reports: RefCell<Vec<Report>>,
    /// 頁面已有的揚聲器，以及上次告訴它的頭部與鏡頭狀態。
    last_cab: RefCell<CabSnapshot>,
}

impl YouTube {
    /// 在 `stage` 畫面之下開啟隱藏的 YouTube WebView（`width` × `height`）。
    pub fn start(stage: &Stage, width: u32, height: u32, user_data: &Path) -> Result<Self, webview::Error> {
        let page_view = OffscreenWebView::new(stage, width, height, user_data)?;
        page_view.log_as("youtube")?;
        page_view.show(false)?;
        stage.add(&page_view, false)?;
        // 貨車揚聲器的聲音處理先行：頁面腳本會以它為基礎建立自己的部分。
        page_view.add_startup_script(concat!(
            include_str!("cab_sound.js"),
            "\n",
            include_str!("youtube.js"),
            "\n",
            include_str!("consent.js")
        ))?;
        answer_consent(&page_view);
        page_view.navigate("https://www.youtube.com/")?;
        Ok(Self {
            page_view,
            frame_size: stage.page_size(),
            queue: RefCell::new(PageQueue::default()),
            sign_in_window: RefCell::new(None),
            awaiting_confirmation: Confirming::default(),
            queued_reports: RefCell::new(Vec::new()),
            last_cab: RefCell::new((None, None, None, None, None)),
        })
    }

    /// 執行駕駛室頁面的指令（`Close` 由呼叫者處理，見 [`YouTube::close`]）。
    pub fn command(&self, command: &Command) -> windows::core::Result<()> {
        match command {
            Command::Show { x, y, width, height, crop } => self.show_picture(*x, *y, *width, *height, *crop),
            Command::Hide => self.page_view.show(false),
            Command::Close => Ok(()),
            Command::SignIn => {
                self.open_or_raise_sign_in();
                Ok(())
            }
            Command::SignOut => {
                self.page_view.delete_cookies()?;
                self.reload()
            }
            command if !command.acceptable() => Ok(()),
            _ => self.forward(command),
        }
    }

    /// 把影片畫面放到畫面上的指定矩形（像素），在駕駛室頁面之下。
    fn show_picture(&self, x: f32, y: f32, width: u32, height: u32, crop: bool) -> windows::core::Result<()> {
        self.forward(&Command::Crop { on: crop })?;
        let page = self.frame_size.get();
        let (x, y, width, height) = within(page, x, y, width, height);
        // 小畫面（例如「正在播放」的小圖）是整個頁面縮小顯示：YouTube
        // 維持螢幕畫質播放，隨時可回到全螢幕；大畫面則是頁面本身的尺寸。
        if width * 2 < page.0 {
            self.page_view.fit(page, x, y, width, height)?;
        } else {
            self.page_view.place(x, y, width, height)?;
        }
        self.page_view.show(true)
    }

    /// 開啟 Google 登入視窗；若已開啟，就把它帶到最前，不重複開。
    fn open_or_raise_sign_in(&self) {
        let mut window_slot = self.sign_in_window.borrow_mut();
        if let Some(window) = window_slot.as_ref() {
            window.bring_forward();
            return;
        }
        match SignInWindow::open(self.page_view.environment(), &signin::YOUTUBE) {
            Ok(window) => {
                *window_slot = Some(window);
                self.queued_reports.borrow_mut().push(Report::SignInWindow(true));
            }
            Err(e) => {
                crate::startup::mark(&format!("host: the YouTube sign-in window couldn't open: {e}"))
            }
        }
    }

    /// 貨車的揚聲器（沒有資料時聲音照原樣播放）、駕駛員頭部位置、鏡頭
    /// 是否在駕駛室外及距離（米；0 表示未知）、音調與是否需要頻譜：
    /// 揚聲器有變才告訴頁面，頭部移動才更新，鏡頭進出或再遠四分之一
    /// 米才更新，音調與頻譜需求有變才更新。
    pub fn cab(
        &self,
        speakers: Option<&[Speaker]>,
        head: Head,
        outside: bool,
        distance: f32,
        equalizer: Equalizer,
        spectrum: bool,
    ) -> windows::core::Result<()> {
        let mut last = self.last_cab.borrow_mut();
        // 頭部先行：揚聲器擺放時，音量是按頭部所在位置定的。
        if last.1 != Some(head) && head.is_sound() {
            last.1 = Some(head);
            self.forward(&Command::Head { head })?;
        }
        if last.0.as_ref().map(Option::as_deref) != Some(speakers) {
            let speakers = speakers.map(<[_]>::to_vec);
            last.0 = Some(speakers.clone());
            self.forward(&Command::Speakers { speakers })?;
        }
        let camera = (outside, if outside { (distance * 4.0).round() / 4.0 } else { 0.0 });
        if last.2 != Some(camera) {
            last.2 = Some(camera);
            self.forward(&Command::Outside { on: camera.0, distance: camera.1 })?;
        }
        if last.3 != Some(equalizer) {
            last.3 = Some(equalizer);
            self.forward(&Command::Equalizer { equalizer })?;
        }
        if last.4 != Some(spectrum) {
            last.4 = Some(spectrum);
            self.forward(&Command::Spectrum { on: spectrum })?;
        }
        Ok(())
    }

    /// 把指令轉交 YouTube 頁面（頁面未就緒時先扣住，見 [`PageQueue`]）。
    fn forward(&self, command: &Command) -> windows::core::Result<()> {
        match self.queue.borrow_mut().enqueue(command) {
            Some(message) => self.page_view.post_json(&message),
            None => Ok(()),
        }
    }

    /// 重新載入 YouTube 頁面，回到首頁（登入狀態可能已在此處或共用
    /// 登入的 YouTube Music 改變）：頁面就緒時會再收到欠它的影片等指令
    /// （見 [`PageQueue::page_arrived`]）。
    pub fn reload(&self) -> windows::core::Result<()> {
        self.page_view.navigate("https://www.youtube.com/")
    }

    /// 自上次呼叫以來 YouTube 頁面說了甚麼，由舊至新，並包括登入視窗
    /// 是否已關閉。頁面表示就緒時，會收到欠它的指令；登入成功後頁面
    /// 會重新載入。
    pub fn take_reports(&self) -> Vec<Report> {
        let mut reports = std::mem::take(&mut *self.queued_reports.borrow_mut());
        self.note_sign_in_progress(&mut reports);
        for message in self.page_view.take_page_messages() {
            if message == r#"{"ready":true}"# {
                for owed in self.queue.borrow_mut().page_arrived() {
                    let _ = self.page_view.post_json(&owed);
                }
            } else if let Some(bars) = speakers::read_spectrum(&message) {
                reports.push(Report::Spectrum(bars));
            } else if let Some(report) = decode_page_message(&message) {
                reports.push(report);
            }
        }
        let signed_in = reports.iter().rev().find_map(|report| match report {
            Report::Account(account) => Some(account.signed_in),
            _ => None,
        });
        if self.awaiting_confirmation.ended(signed_in) {
            reports.push(Report::Confirming(false));
        }
        reports
    }

    /// 登入視窗若已結束（登入成功或直接關閉），記下這件事；登入成功
    /// 時重新載入頁面，並開始等它確認已登入。
    fn note_sign_in_progress(&self, reports: &mut Vec<Report>) {
        let progress = self.sign_in_window.borrow().as_ref().map(SignInWindow::progress);
        if let Some(progress @ (Progress::SignedIn | Progress::Closed)) = progress {
            self.sign_in_window.borrow_mut().take();
            reports.push(Report::SignInWindow(false));
            if progress == Progress::SignedIn {
                let _ = self.reload();
                self.awaiting_confirmation.start();
                reports.push(Report::Confirming(true));
            }
        }
    }

    /// WebView 自上次呼叫以來是否失敗（失敗後會被關閉，需要時重新開啟）。
    pub fn failed(&self) -> bool {
        self.page_view.take_failure().is_some()
    }

    /// 把 WebView 移出畫面；它會在被丟棄時關閉。
    pub fn close(self, stage: &Stage) {
        let _ = stage.remove(&self.page_view);
    }
}

/// 解讀 YouTube 頁面的一則訊息：查詢答案（帶 `answer`）、是否已登入
/// （`account`），或播放狀態。三者都先過濾才轉交。
fn decode_page_message(message: &str) -> Option<Report> {
    let mut value: serde_json::Value = serde_json::from_str(message).ok()?;
    if let Some(account) = value.get_mut("account") {
        serde_json::from_value::<Account>(account.take())
            .ok()
            .map(|account| Report::Account(account.cleaned()))
    } else if value.get("answer").is_some() {
        serde_json::from_value::<Answer>(value)
            .ok()
            .map(|answer| Report::Answer(Box::new(answer.cleaned())))
    } else {
        serde_json::from_value::<State>(value)
            .ok()
            .map(|state| Report::State(Box::new(state.cleaned())))
    }
}

/// 給 YouTube 頁面的指令佇列（JSON 訊息）。頁面就緒前送出的訊息會
/// 落空，所以先扣住，等它表示就緒才送；頁面重新載入後，會再收到
/// 影片、音量等欠它的指令（新設定檔上 YouTube 首頁會自行重新載入
/// 一次，帶 `?themeRefresh=1`，之前要求的影片會隨之消失）。
#[derive(Default)]
struct PageQueue {
    page_ready: bool,
    waiting: Vec<String>,
    remembered_video: Option<String>,
    remembered_volume: Option<String>,
    remembered_language: Option<String>,
    remembered_crop: Option<String>,
    remembered_captions: Option<String>,
    remembered_quality: Option<String>,
    remembered_rate: Option<String>,
    remembered_speakers: Option<String>,
    remembered_head: Option<String>,
    remembered_outside: Option<String>,
    remembered_equalizer: Option<String>,
    remembered_spectrum: Option<String>,
}

impl PageQueue {
    /// 指令若可立即送出，回傳要送的訊息；否則扣住並回傳 `None`。
    /// 需要在頁面重新載入後重送的指令，會記下最新一則。
    fn enqueue(&mut self, command: &Command) -> Option<String> {
        let message = serde_json::to_string(command).expect("commands serialise");
        self.remember(command, &message);
        if self.page_ready {
            Some(message)
        } else {
            self.waiting.push(message);
            None
        }
    }

    fn remember(&mut self, command: &Command, message: &str) {
        let slot = match command {
            Command::Load { .. } => &mut self.remembered_video,
            Command::Volume { .. } => &mut self.remembered_volume,
            Command::Language { .. } => &mut self.remembered_language,
            Command::Crop { .. } => &mut self.remembered_crop,
            Command::Captions { .. } => &mut self.remembered_captions,
            Command::Quality { .. } => &mut self.remembered_quality,
            Command::Rate { .. } => &mut self.remembered_rate,
            Command::Speakers { .. } => &mut self.remembered_speakers,
            Command::Head { .. } => &mut self.remembered_head,
            Command::Outside { .. } => &mut self.remembered_outside,
            Command::Equalizer { .. } => &mut self.remembered_equalizer,
            Command::Spectrum { .. } => &mut self.remembered_spectrum,
            _ => return,
        };
        *slot = Some(message.to_owned());
    }

    /// 頁面表示就緒：回傳要依序送給它的訊息。第一次是扣住的全部；
    /// 之後重新載入時，依次是語言、裁切、音量、字幕、畫質、速度、
    /// 揚聲器、頭部、鏡頭、音調、頻譜，最後是影片。
    fn page_arrived(&mut self) -> Vec<String> {
        if std::mem::replace(&mut self.page_ready, true) {
            [
                &self.remembered_language,
                &self.remembered_crop,
                &self.remembered_volume,
                &self.remembered_captions,
                &self.remembered_quality,
                &self.remembered_rate,
                &self.remembered_speakers,
                &self.remembered_head,
                &self.remembered_outside,
                &self.remembered_equalizer,
                &self.remembered_spectrum,
                &self.remembered_video,
            ]
            .into_iter()
            .flatten()
            .cloned()
            .collect()
        } else {
            std::mem::take(&mut self.waiting)
        }
    }
}

/// 把矩形收進畫面範圍之內，寬高至少各一像素。
pub(crate) fn within(
    (frame_width, frame_height): (u32, u32),
    x: f32,
    y: f32,
    width: u32,
    height: u32,
) -> (f32, f32, u32, u32) {
    let kept_x = x.clamp(0.0, frame_width as f32 - 1.0);
    let kept_y = y.clamp(0.0, frame_height as f32 - 1.0);
    let kept_width = width.clamp(1, frame_width - kept_x as u32);
    let kept_height = height.clamp(1, frame_height - kept_y as u32);
    (kept_x, kept_y, kept_width, kept_height)
}

/// YouTube 影片識別碼：11 個字母、數字、`-` 或 `_`。
pub(crate) fn is_video_id(id: &str) -> bool {
    identifier_shape(id, 11..=11, b"-_")
}

/// `{"type":"youtube","state":{...}}`：YouTube 播放器的播放狀態
/// （`null` 表示沒有 YouTube 在運行）。
pub fn state_message(state: Option<&State>) -> String {
    serde_json::json!({ "type": "youtube", "state": state }).to_string()
}

/// `{"type":"youtubeAccount","signedIn":…,"avatar":…}`：YouTube 頁面
/// 是否已登入。
pub fn account_message(account: &Account) -> String {
    let mut message = serde_json::to_value(account).expect("accounts serialise");
    message["type"] = "youtubeAccount".into();
    message.to_string()
}

/// `{"type":"youtubeSignIn","open":…}`：登入視窗是否開啟。
pub fn sign_in_message(open: bool) -> String {
    serde_json::json!({ "type": "youtubeSignIn", "open": open }).to_string()
}

/// `{"type":"youtubeAnswer","id":…,"videos":[…],…}`：YouTube 對駕駛室
/// 頁面問題的答案。
pub fn answer_message(answer: &Answer) -> String {
    let mut message = serde_json::to_value(answer).expect("answers serialise");
    message["type"] = "youtubeAnswer".into();
    message.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    /// 頁面指令的讀法與轉交寫法。
    fn reads_the_pages_commands() {
        let read = |text: &str| serde_json::from_str::<Command>(text).ok();
        assert_eq!(
            read(r#"{"action":"load","video":"dQw4w9WgXcQ"}"#),
            Some(Command::Load { video: "dQw4w9WgXcQ".into(), start: None })
        );
        assert_eq!(read(r#"{"action":"seek","seconds":61.5}"#), Some(Command::Seek { seconds: 61.5 }));
        assert_eq!(
            read(r#"{"action":"show","x":0,"y":0,"width":1280,"height":720}"#),
            Some(Command::Show { x: 0.0, y: 0.0, width: 1280, height: 720, crop: false })
        );
        assert_eq!(
            read(r#"{"action":"show","x":8,"y":9,"width":372,"height":200,"crop":true}"#),
            Some(Command::Show { x: 8.0, y: 9.0, width: 372, height: 200, crop: true })
        );
        assert_eq!(read(r#"{"action":"close"}"#), Some(Command::Close));
        assert_eq!(read(r#"{"action":"explode"}"#), None);
        assert_eq!(
            serde_json::to_string(&Command::Volume { percent: 40 }).unwrap(),
            r#"{"action":"volume","percent":40}"#
        );
    }

    #[test]
    /// 只播放形狀像影片識別碼的東西。
    fn plays_only_what_looks_like_a_video() {
        assert!(is_video_id("dQw4w9WgXcQ") && is_video_id("1-LpQekNa9g"));
        assert!(!is_video_id("dQw4w9WgXc") && !is_video_id("dQw4w9WgXcQ'") && !is_video_id("');alert(1)//"));
    }

    #[test]
    /// 頁面就緒前扣住指令；重新載入後再給音量與最新影片。
    fn holds_commands_for_the_page_and_gives_a_reloaded_page_the_video_again() {
        let mut queue = PageQueue::default();
        let volume = Command::Volume { percent: 40 };
        let load = |video: &str| Command::Load { video: video.into(), start: None };
        assert_eq!(queue.enqueue(&volume), None);
        assert_eq!(queue.enqueue(&load("dQw4w9WgXcQ")), None);
        assert_eq!(queue.enqueue(&Command::Pause), None);
        assert_eq!(
            queue.page_arrived(),
            [
                r#"{"action":"volume","percent":40}"#,
                r#"{"action":"load","video":"dQw4w9WgXcQ"}"#,
                r#"{"action":"pause"}"#
            ]
        );
        assert_eq!(queue.enqueue(&load("kJQP7kiw5Fk")).as_deref(), Some(r#"{"action":"load","video":"kJQP7kiw5Fk"}"#));
        assert_eq!(queue.enqueue(&Command::Play).as_deref(), Some(r#"{"action":"play"}"#));
        assert_eq!(
            queue.page_arrived(),
            [r#"{"action":"volume","percent":40}"#, r#"{"action":"load","video":"kJQP7kiw5Fk"}"#]
        );
        assert!(queue.enqueue(&Command::Language { code: "tr".into() }).is_some());
        assert_eq!(queue.page_arrived()[0], r#"{"action":"language","code":"tr"}"#);
    }

    #[test]
    /// 只接受形狀合理的查詢。
    fn takes_only_sound_questions() {
        let sound = |text: &str| serde_json::from_str::<Command>(text).unwrap().acceptable();
        assert!(sound(r#"{"action":"search","id":1,"query":"ets2 scania"}"#));
        assert!(sound(r#"{"action":"search","id":2,"query":"","more":"EvgCEgtldHMy-_%3D"}"#));
        assert!(!sound(r#"{"action":"search","id":2,"query":"","more":"<script>"}"#));
        assert!(sound(r#"{"action":"suggest","id":3,"query":"ets2 sca"}"#));
        assert!(!sound(r#"{"action":"suggest","id":3,"query":"  "}"#));
        assert!(sound(r#"{"action":"related","id":4,"video":"kJQP7kiw5Fk"}"#));
        assert!(!sound(r#"{"action":"related","id":4,"video":"x"}"#));
        assert!(sound(r#"{"action":"language","code":"tr"}"#));
        assert!(!sound(r#"{"action":"language","code":"tr&x=1"}"#));
        assert!(!sound(&format!(r#"{{"action":"search","id":1,"query":"{}"}}"#, "a".repeat(201))));
    }

    #[test]
    /// 只轉交影片的欄位與 YouTube 的圖片。
    fn passes_on_only_a_videos_fields_and_youtubes_images() {
        let message = r#"{"answer":7,"videos":[
            {"video":"s8YcZxzPxLs","title":"ETS 2 1.60 SCANIA","channel":"BALPORSUGU","avatar":"https://yt3.ggpht.com/a","thumbnail":"https://i.ytimg.com/vi/s8YcZxzPxLs/hq720.jpg","duration":"13:34","views":"17K","age":"2mo ago","live":false,"extra":"<img src=x>"},
            {"video":"rFZHOHl-L8A","title":"lofi hip hop radio","channel":"Lofi Girl","avatar":"https://evil.example/a.png","thumbnail":"javascript:alert(1)","duration":"","views":"14M","age":"","live":true},
            {"video":"bad","title":"Not a video","channel":"x"}
        ],"more":"EvgC"}"#;
        let Some(Report::Answer(answer)) = decode_page_message(message) else { panic!("an answer") };
        let videos = answer.videos.as_ref().unwrap();
        assert_eq!(videos.len(), 2);
        assert_eq!(videos[0].avatar.as_deref(), Some("https://yt3.ggpht.com/a"));
        assert_eq!((videos[1].avatar.as_deref(), videos[1].thumbnail.as_deref()), (None, None));
        assert_eq!(
            answer_message(&answer),
            r#"{"id":7,"more":"EvgC","type":"youtubeAnswer","videos":[{"age":"2mo ago","avatar":"https://yt3.ggpht.com/a","channel":"BALPORSUGU","duration":"13:34","live":false,"thumbnail":"https://i.ytimg.com/vi/s8YcZxzPxLs/hq720.jpg","title":"ETS 2 1.60 SCANIA","video":"s8YcZxzPxLs","views":"17K"},{"age":"","avatar":null,"channel":"Lofi Girl","duration":"","live":true,"thumbnail":null,"title":"lofi hip hop radio","video":"rFZHOHl-L8A","views":"14M"}]}"#
        );
        let Some(Report::Answer(answer)) = decode_page_message(r#"{"answer":8,"failed":true}"#) else { panic!() };
        assert_eq!(answer_message(&answer), r#"{"failed":true,"id":8,"type":"youtubeAnswer"}"#);
        let state = r#"{"video":"dQw4w9WgXcQ","title":"t","author":"a","live":false,"state":1,"time":1,"duration":2,"volume":3,"ad":false}"#;
        assert!(matches!(decode_page_message(state), Some(Report::State(_))));
    }

    #[test]
    /// 只轉交真實頻道與其 YouTube 圖片。
    fn passes_on_only_real_channels_and_their_youtube_pictures() {
        let message = r#"{"answer":9,"channels":[
            {"channel":"UCSJ4gkVC6NrvII8umztf0Ow","name":"Lofi Girl","avatar":"https://yt3.googleusercontent.com/a","banner":"https://evil.example/b.png","handle":"@LofiGirl","subscribers":"15.8M subscribers","videos":"468 videos","extra":"x"},
            {"channel":"not-a-channel","name":"Nope"}
        ],"channel":{"channel":"UCSJ4gkVC6NrvII8umztf0Ow","name":"Lofi Girl"},
        "videos":[{"video":"dQw4w9WgXcQ","title":"t","channel":"c","channelId":"javascript:x"}]}"#;
        let Some(Report::Answer(answer)) = decode_page_message(message) else { panic!("an answer") };
        let channels = answer.channels.as_ref().unwrap();
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].avatar.as_deref(), Some("https://yt3.googleusercontent.com/a"));
        assert_eq!(channels[0].banner, None);
        assert_eq!(answer.channel.as_ref().map(|c| c.name.as_str()), Some("Lofi Girl"));
        assert_eq!(answer.videos.as_ref().unwrap()[0].channel_id, None);
        let sound = |text: &str| serde_json::from_str::<Command>(text).unwrap().acceptable();
        assert!(sound(r#"{"action":"channel","id":1,"channel":"UCSJ4gkVC6NrvII8umztf0Ow"}"#));
        assert!(!sound(r#"{"action":"channel","id":1,"channel":"@LofiGirl"}"#));
        assert!(sound(r#"{"action":"search","id":2,"query":"ets2","filter":"channels"}"#));
        assert!(
            serde_json::from_str::<Command>(r#"{"action":"search","id":2,"query":"x","filter":"shorts"}"#).is_err()
        );
        assert!(sound(r#"{"action":"subscribe","id":3,"channel":"UCSJ4gkVC6NrvII8umztf0Ow","on":true}"#));
        assert!(!sound(r#"{"action":"subscribe","id":3,"channel":"UC","on":true}"#));
        assert!(looks_like_channel_id("UC0h3_FaL9Vdj1t4Bz3AGblA") && !looks_like_channel_id("UC0h3_FaL9Vdj1t4Bz3AGbl"));
    }

    #[test]
    /// 只轉交是否已登入與 Google 的頭像。
    fn passes_on_only_whether_signed_in_and_a_googles_picture() {
        let read = |text: &str| match decode_page_message(text) {
            Some(Report::Account(account)) => account_message(&account),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            read(
                r#"{"account":{"signedIn":true,"avatar":"https://yt3.ggpht.com/me=s88","name":"Someone","email":"x@y"}}"#
            ),
            r#"{"avatar":"https://yt3.ggpht.com/me=s88","signedIn":true,"type":"youtubeAccount"}"#
        );
        assert_eq!(
            read(r#"{"account":{"signedIn":true,"avatar":"https://evil.example/track.png"}}"#),
            r#"{"avatar":null,"signedIn":true,"type":"youtubeAccount"}"#
        );
        assert_eq!(
            read(r#"{"account":{"signedIn":false,"avatar":"https://yt3.ggpht.com/me"}}"#),
            r#"{"avatar":null,"signedIn":false,"type":"youtubeAccount"}"#
        );
        assert_eq!(sign_in_message(true), r#"{"open":true,"type":"youtubeSignIn"}"#);
        let sound = |text: &str| serde_json::from_str::<Command>(text).unwrap().acceptable();
        assert!(sound(r#"{"action":"feed","id":1,"which":"subscriptions"}"#));
        assert!(!sound(r#"{"action":"feed","id":1,"which":"home","more":"no spaces"}"#));
        assert!(serde_json::from_str::<Command>(r#"{"action":"feed","id":1,"which":"history"}"#).is_err());
    }

    #[test]
    /// 影片畫面保持在畫面範圍內。
    fn keeps_the_video_on_the_frame() {
        assert_eq!(within((1280, 720), 0.0, 0.0, 1280, 720), (0.0, 0.0, 1280, 720));
        assert_eq!(within((1280, 720), 900.0, 600.0, 1280, 720), (900.0, 600.0, 380, 120));
        assert_eq!(within((1280, 720), -50.0, 0.0, 0, 9999), (0.0, 0.0, 1, 720));
    }

    #[test]
    /// 只轉交播放器自家的欄位。
    fn passes_on_only_the_players_own_fields() {
        let report = r#"{"video":"dQw4w9WgXcQ","title":"Never Gonna Give You Up","author":"Rick Astley","live":false,
            "state":1,"time":12.3,"duration":213,"volume":100,"ad":false,"extra":"<img src=x>"}"#;
        let state: State = serde_json::from_str(report).unwrap();
        assert_eq!(
            state_message(Some(&state)),
            r#"{"state":{"ad":false,"audioTrack":null,"audioTracks":[],"author":"Rick Astley","caption":null,"captions":[],"duration":213.0,"live":false,"qualities":[],"quality":"","qualityLabel":"","rate":0.0,"rates":[],"stableVolume":null,"state":1,"time":12.3,"title":"Never Gonna Give You Up","video":"dQw4w9WgXcQ","voiceBoost":null,"volume":100.0},"type":"youtube"}"#
        );
        assert_eq!(state_message(None), r#"{"state":null,"type":"youtube"}"#);
    }

    #[test]
    /// 只轉交真實存在的字幕與畫質。
    fn passes_on_only_real_captions_and_qualities() {
        let report = r#"{"video":"dQw4w9WgXcQ","title":"t","author":"a","live":false,"state":1,"time":1,"duration":2,
            "volume":3,"ad":false,"captions":[{"track":".en","name":"English"},{"track":"a.en","name":"English (auto-generated)"},
            {"track":"<b>","name":"x"}],"caption":"a.en","qualities":[{"quality":"hd1080","label":"1080p60"},
            {"quality":"evil","label":"x"}],"quality":"hd9999","qualityLabel":"720p"}"#;
        let Some(Report::State(state)) = decode_page_message(report) else { panic!("a state") };
        assert_eq!(state.captions.iter().map(|t| t.track.as_str()).collect::<Vec<_>>(), [".en", "a.en"]);
        assert_eq!(state.caption.as_deref(), Some("a.en"));
        assert_eq!(state.qualities, [QualityLevel { quality: "hd1080".into(), label: "1080p60".into() }]);
        assert_eq!((state.quality.as_str(), state.quality_label.as_str()), ("auto", "720p"));
        let older = r#"{"video":null,"title":"","author":"","live":false,"state":-1,"time":0,"duration":0,"volume":100,"ad":false}"#;
        let Some(Report::State(state)) = decode_page_message(older) else { panic!("a state") };
        assert!(state.captions.is_empty() && state.caption.is_none() && state.quality == "auto");
        let sound = |text: &str| serde_json::from_str::<Command>(text).unwrap().acceptable();
        assert!(sound(r#"{"action":"captions","track":"a.en"}"#) && sound(r#"{"action":"captions","track":null}"#));
        assert!(!sound(r#"{"action":"captions","track":"en'); alert(1)"}"#));
        assert!(
            sound(r#"{"action":"quality","quality":"hd720"}"#) && sound(r#"{"action":"quality","quality":"auto"}"#)
        );
        assert!(!sound(r#"{"action":"quality","quality":"8k"}"#));
        let mut queue = PageQueue::default();
        queue.page_arrived();
        queue.enqueue(&Command::Quality { quality: "hd720".into() });
        queue.enqueue(&Command::Captions { track: Some(".en".into()) });
        queue.enqueue(&Command::Load { video: "dQw4w9WgXcQ".into(), start: None });
        assert_eq!(
            queue.page_arrived(),
            [
                r#"{"action":"captions","track":".en"}"#,
                r#"{"action":"quality","quality":"hd720"}"#,
                r#"{"action":"load","video":"dQw4w9WgXcQ"}"#
            ]
        );
    }

    #[test]
    /// 貨車揚聲器只告訴頁面一次，頭部隨移動更新。
    fn tells_the_page_the_trucks_speakers_once_and_the_head_as_it_moves() {
        let head = Head { x: 0.0, y: 0.3, z: 0.1, heading: 0.0, pitch: 0.0 };
        let speakers = Command::Speakers { speakers: speakers::in_truck("scania.s_2016").map(<[_]>::to_vec) };
        let message = serde_json::to_string(&speakers).unwrap();
        assert!(
            message.starts_with(
                r#"{"action":"speakers","speakers":[{"band":[80.0,2000.0],"level":0.0,"channel":"left","at":[-1.065,"#
            ),
            "{message}"
        );
        assert_eq!(
            serde_json::to_string(&Command::Head { head }).unwrap(),
            r#"{"action":"head","x":0.0,"y":0.3,"z":0.1,"heading":0.0,"pitch":0.0}"#
        );
        assert_eq!(
            serde_json::to_string(&Command::Speakers { speakers: None }).unwrap(),
            r#"{"action":"speakers","speakers":null}"#
        );
        let sound = |text: &str| serde_json::from_str::<Command>(text).unwrap().acceptable();
        assert!(!sound(r#"{"action":"head","x":1e30,"y":0,"z":0,"heading":0,"pitch":0}"#));
        let mut queue = PageQueue::default();
        queue.page_arrived();
        queue.enqueue(&speakers);
        queue.enqueue(&Command::Head { head });
        queue.enqueue(&Command::Head { head: Head { x: 0.1, ..head } });
        queue.enqueue(&Command::Load { video: "dQw4w9WgXcQ".into(), start: None });
        let again = queue.page_arrived();
        assert_eq!(again.len(), 3);
        assert!(again[0].contains("speakers") && again[1].contains(r#""x":0.1"#) && again[2].contains("load"));
    }

    #[test]
    /// 只轉交真實存在的速度與音軌。
    fn passes_on_only_real_speeds_and_audio_tracks() {
        let report = r#"{"video":"0e3GPea1Tyg","title":"t","author":"a","live":false,"state":1,"time":1,"duration":2,
            "volume":3,"ad":false,"rates":[0.25,1,2,1e9],"rate":1.5,
            "audioTracks":[{"id":"251;Cg8KBWFjb250EgZkdWJiZWQKCgoEbGFuZxICYXI","name":"Arabic","original":false},
                {"id":"<script>","name":"x"}],"audioTrack":"251;Cg8KBWFjb250EgZkdWJiZWQKCgoEbGFuZxICYXI",
            "stableVolume":true,"voiceBoost":null}"#;
        let Some(Report::State(state)) = decode_page_message(report) else { panic!("a state") };
        assert_eq!(state.rates, [0.25, 1.0, 2.0]);
        assert_eq!(
            (state.rate, state.audio_tracks.len(), state.stable_volume, state.voice_boost),
            (1.5, 1, Some(true), None)
        );
        let sound = |text: &str| serde_json::from_str::<Command>(text).unwrap().acceptable();
        assert!(sound(r#"{"action":"rate","rate":1.75}"#) && !sound(r#"{"action":"rate","rate":8}"#));
        assert!(sound(r#"{"action":"audioTrack","id":"251;Cg8KBWFjb250EgZkdWJiZWQKCgoEbGFuZxICYXI"}"#));
        assert!(!sound(r#"{"action":"audioTrack","id":"'); alert(1)"}"#));
        assert!(sound(r#"{"action":"stableVolume","on":false}"#) && sound(r#"{"action":"voiceBoost","on":true}"#));
    }

    #[test]
    /// 只轉交真實存在的播放清單。
    fn passes_on_only_real_playlists() {
        let message = r#"{"answer":11,"playlists":[
            {"playlist":"PLrhhD0hhguUTrI2KtNh2pctWsQis_ZsNn","title":"ETS2 - Music","channel":"ProMods","channelId":"UCAcwxWm5d4gTton-uSs3ExA","thumbnail":"https://i.ytimg.com/vi/CKpymgMrwfA/hq720.jpg","count":"13 videos","after":2},
            {"playlist":"PL x","title":"Nope"},
            {"playlist":"PLOzDu-MXXLliO9fBNZOQTBDddoA3FzZUo","title":"lofi","thumbnail":"https://evil.example/a.png","channelId":"@x"}
        ],"playlist":{"playlist":"../VL","title":"x"}}"#;
        let Some(Report::Answer(answer)) = decode_page_message(message) else { panic!("an answer") };
        let playlists = answer.playlists.as_ref().unwrap();
        assert_eq!(playlists.len(), 2);
        assert_eq!((playlists[0].after, playlists[0].count.as_str()), (2, "13 videos"));
        assert_eq!((playlists[1].thumbnail.as_deref(), playlists[1].channel_id.as_deref()), (None, None));
        assert_eq!(answer.playlist, None);
        let sound = |text: &str| serde_json::from_str::<Command>(text).unwrap().acceptable();
        assert!(sound(r#"{"action":"playlist","id":1,"playlist":"PLrhhD0hhguUTrI2KtNh2pctWsQis_ZsNn"}"#));
        assert!(sound(r#"{"action":"playlist","id":1,"playlist":"WL","more":"4qmFsgI"}"#));
        assert!(!sound(r#"{"action":"playlist","id":1,"playlist":"PL/../x"}"#));
        assert!(sound(r#"{"action":"search","id":2,"query":"ets2 music","filter":"playlists"}"#));
    }

    #[test]
    #[ignore = "opens a window on the desktop"]
    /// 登入視窗在 YouTube 頁面旁的生命週期：開啟 Google 登入，關閉時有通知。需要 WebView2 與網絡，以 --ignored 執行。
    fn opens_and_closes_the_sign_in_window() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
        // 安全前提：只在本測試自己的執行緒／視窗上操作，見下行。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data = std::env::temp_dir().join(format!("westplay-sign-in-test-{}", std::process::id()));
        let stage = Stage::new(1280, 720).unwrap();
        let youtube = YouTube::start(&stage, 1280, 720, &user_data).unwrap();
        let pump = |seconds: u64, reports: &mut Vec<Report>| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                reports.extend(youtube.take_reports());
            }
        };
        let mut reports = Vec::new();
        pump(3, &mut reports);
        youtube.command(&Command::SignIn).unwrap();
        youtube.command(&Command::SignIn).unwrap();
        pump(8, &mut reports);
        // 安全前提：只在本測試自己的執行緒／視窗上操作，見下行。
        let window = unsafe { FindWindowW(windows::core::w!("WestPlaySignIn"), None) }.expect("the sign-in window");
        assert_eq!(reports.iter().filter(|r| **r == Report::SignInWindow(true)).count(), 1);
        assert_eq!(youtube.sign_in_window.borrow().as_ref().map(SignInWindow::progress), Some(Progress::Signing));
        // 安全前提：只在本測試自己的執行緒／視窗上操作，見下行。
        unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
        pump(2, &mut reports);
        assert!(reports.contains(&Report::SignInWindow(false)), "{reports:?}");
        assert!(youtube.sign_in_window.borrow().is_none());
        youtube.close(&stage);
        crate::pump_messages();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&user_data);
    }

    #[test]
    #[ignore = "asks youtube.com"]
    /// 真實查詢：YouTube 以所要求語言回答搜尋、建議與接下來播放。需要網絡與 WebView2，以 --ignored 執行。
    fn answers_searches_suggestions_and_up_next() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全前提：只在本測試自己的執行緒／視窗上操作，見下行。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data = std::env::temp_dir().join("westplay-youtube-answers");
        let stage = Stage::new(1280, 720).unwrap();
        let youtube = YouTube::start(&stage, 1280, 720, &user_data).unwrap();
        youtube.command(&Command::Language { code: "tr".into() }).unwrap();
        youtube.command(&Command::Search { id: 1, query: "ets2 scania".into(), more: None, filter: None }).unwrap();
        youtube.command(&Command::Suggest { id: 2, query: "ets2 sca".into() }).unwrap();
        youtube.command(&Command::Related { id: 3, video: "kJQP7kiw5Fk".into() }).unwrap();
        youtube
            .command(&Command::Search {
                id: 5,
                query: "lofi girl".into(),
                more: None,
                filter: Some(SearchFilter::Channels),
            })
            .unwrap();
        youtube.command(&Command::Channel { id: 6, channel: "UCSJ4gkVC6NrvII8umztf0Ow".into(), more: None }).unwrap();
        youtube
            .command(&Command::Search { id: 7, query: "lofi hip hop playlist".into(), more: None, filter: None })
            .unwrap();
        youtube
            .command(&Command::Search {
                id: 8,
                query: "ets2 music".into(),
                more: None,
                filter: Some(SearchFilter::Playlists),
            })
            .unwrap();
        youtube
            .command(&Command::Playlist { id: 9, playlist: "PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI".into(), more: None })
            .unwrap();
        let mut answers = std::collections::HashMap::new();
        let started = std::time::Instant::now();
        let until = |answers: &std::collections::HashMap<u32, Answer>, count| {
            answers.len() < count && started.elapsed() < std::time::Duration::from_secs(60)
        };
        let mut asked_more = false;
        let mut account = None;
        let mut asked_more_of_the_playlist = false;
        while until(&answers, 10) || (account.is_none() && started.elapsed() < std::time::Duration::from_secs(60)) {
            crate::pump_messages();
            std::thread::sleep(std::time::Duration::from_millis(20));
            for report in youtube.take_reports() {
                match report {
                    Report::Answer(answer) => {
                        println!(
                            "{:>5.1} s  answer {}: {}",
                            started.elapsed().as_secs_f32(),
                            answer.answer,
                            answer_message(&answer).chars().take(300).collect::<String>()
                        );
                        answers.insert(answer.answer, *answer);
                    }
                    Report::Account(told) => {
                        println!("{:>5.1} s  account: signed in {}", started.elapsed().as_secs_f32(), told.signed_in);
                        account = Some(told);
                    }
                    _ => {}
                }
            }
            if let (false, Some(more)) = (asked_more, answers.get(&1).and_then(|a| a.more.clone())) {
                youtube
                    .command(&Command::Search { id: 4, query: String::new(), more: Some(more), filter: None })
                    .unwrap();
                asked_more = true;
            }
            if let (false, Some(more)) = (asked_more_of_the_playlist, answers.get(&9).and_then(|a| a.more.clone())) {
                let playlist = "PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI".into();
                youtube.command(&Command::Playlist { id: 10, playlist, more: Some(more) }).unwrap();
                asked_more_of_the_playlist = true;
            }
        }
        let videos = |id| answers.get(&id).and_then(|a: &Answer| a.videos.clone()).unwrap_or_default();
        for (id, what) in [(1, "search"), (3, "Up next"), (4, "more of the search")] {
            let found = videos(id);
            assert!(found.len() >= 5, "{what}: {} videos", found.len());
            assert!(found.iter().all(|v| !v.title.is_empty() && v.thumbnail.is_some()), "{what}: {found:?}");
            assert!(
                found.iter().filter(|v| !v.channel.is_empty() && v.avatar.is_some()).count() >= found.len() / 2,
                "{what}"
            );
        }
        let suggestions = answers.get(&2).and_then(|a| a.suggestions.clone()).unwrap_or_default();
        assert!(suggestions.iter().any(|s| s.starts_with("ets2 sca")), "{suggestions:?}");
        let found = answers.get(&5).and_then(|a| a.channels.clone()).unwrap_or_default();
        assert!(found.iter().any(|c| c.channel == "UCSJ4gkVC6NrvII8umztf0Ow"), "{found:?}");
        let page = answers.get(&6).expect("the channel's page");
        let channel = page.channel.as_ref().expect("the channel's header");
        println!("channel: {channel:?}");
        assert_eq!(channel.name, "Lofi Girl");
        assert!(channel.handle.starts_with('@') && !channel.subscribers.is_empty() && channel.banner.is_some());
        assert_eq!(channel.subscribed, None);
        assert!(page.videos.as_ref().is_some_and(|v| v.len() >= 10) && page.more.is_some());
        assert!(videos(1).iter().chain(&videos(3)).filter(|v| v.channel_id.is_some()).count() >= 5);
        let found = |id| answers.get(&id).and_then(|a: &Answer| a.playlists.clone()).unwrap_or_default();
        println!(
            "playlists in a search: {:?}",
            found(7).iter().map(|p| (&p.title, &p.count, p.after)).collect::<Vec<_>>()
        );
        assert!(!found(7).is_empty() && found(8).len() >= 5, "{:?} {:?}", found(7), found(8));
        let whole = |p: &Playlist| {
            !p.title.is_empty() && p.thumbnail.is_some() && !p.count.is_empty() && !p.playlist.starts_with("RD")
        };
        assert!(found(8).iter().all(whole), "{:?}", found(8));
        let page = answers.get(&9).expect("the playlist's page");
        let playlist = page.playlist.as_ref().expect("the playlist's header");
        println!("playlist: {playlist:?}");
        assert!(!playlist.title.is_empty() && !playlist.count.is_empty() && playlist.thumbnail.is_some());
        assert_eq!(page.videos.as_ref().map(Vec::len), Some(100), "a playlist page's hundred");
        assert!(page.more.is_some());
        assert!(videos(10).len() >= 20, "the playlist's next videos: {}", videos(10).len());
        assert!(
            videos(9).iter().all(|v| !v.title.is_empty() && v.thumbnail.is_some() && !v.channel.is_empty()),
            "{:?}",
            videos(9)
        );
        assert_eq!(account, Some(Account { signed_in: false, avatar: None }));
        youtube.close(&stage);
    }

    #[test]
    #[ignore = "plays a video from youtube.com"]
    /// 真實播放：字幕語言與畫質維持所選，之後回復 YouTube 自家選擇。需要網絡與 WebView2，以 --ignored 執行。
    fn keeps_captions_and_quality_to_whats_chosen() {
        const VIDEO: &str = "dQw4w9WgXcQ";
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全前提：只在本測試自己的執行緒／視窗上操作，見下行。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data = std::env::temp_dir().join(format!("westplay-youtube-captions-{}", std::process::id()));
        let stage = Stage::new(1280, 720).unwrap();
        let youtube = YouTube::start(&stage, 1280, 720, &user_data).unwrap();
        youtube.command(&Command::Volume { percent: 0 }).unwrap();
        youtube.command(&Command::Captions { track: Some("a.ja".into()) }).unwrap();
        youtube.command(&Command::Quality { quality: "medium".into() }).unwrap();
        youtube.command(&Command::Load { video: VIDEO.into(), start: None }).unwrap();
        let started = std::time::Instant::now();
        let mut last: Option<State> = None;
        let mut until = |video: &str, what: &str, seconds: u64, done: &dyn Fn(&State) -> bool| {
            let from = std::time::Instant::now();
            loop {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in youtube.take_reports() {
                    if let Report::State(state) = report {
                        let seen = (state.state, state.caption.clone(), state.quality_label.clone());
                        if last.as_ref().map(|l| (l.state, l.caption.clone(), l.quality_label.clone())) != Some(seen) {
                            println!(
                                "{:>5.1} s  state {} caption {:?} quality {} ({}) of {:?}",
                                started.elapsed().as_secs_f32(),
                                state.state,
                                state.caption,
                                state.quality_label,
                                state.quality,
                                state.qualities.iter().map(|q| q.label.as_str()).collect::<Vec<_>>()
                            );
                        }
                        last = Some(*state);
                    }
                }
                if last.as_ref().is_some_and(|state| state.video.as_deref() == Some(video) && done(state)) {
                    return last.clone().unwrap();
                }
                assert!(from.elapsed() < std::time::Duration::from_secs(seconds), "{what}: {last:?}");
            }
        };
        let state = until(VIDEO, "playing in Japanese at 360p", 45, &|s| {
            s.state == 1 && s.time > 2.0 && s.quality_label == "360p"
        });
        assert_eq!(state.caption.as_deref(), Some(".ja"));
        assert!(state.captions.iter().any(|t| t.track == ".en" && !t.name.is_empty()), "{:?}", state.captions);
        assert!(state.qualities.len() >= 6 && state.qualities[0].quality == "hd2160", "{:?}", state.qualities);
        youtube.command(&Command::Captions { track: None }).unwrap();
        youtube.command(&Command::Quality { quality: "hd720".into() }).unwrap();
        until(VIDEO, "no captions, at 720p", 20, &|s| s.caption.is_none() && s.quality_label.starts_with("720p"));
        youtube.command(&Command::Quality { quality: "auto".into() }).unwrap();
        until(VIDEO, "YouTube's own quality", 10, &|s| s.quality == "auto");
        const AUTOMATIC: &str = "s8YcZxzPxLs";
        youtube.command(&Command::Captions { track: Some(".tr".into()) }).unwrap();
        youtube.command(&Command::Load { video: AUTOMATIC.into(), start: Some(30.0) }).unwrap();
        let state = until(AUTOMATIC, "automatic Turkish captions", 30, &|s| s.state == 1 && s.caption.is_some());
        assert_eq!(state.caption.as_deref(), Some("a.tr"));
        youtube.close(&stage);
        crate::pump_messages();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&user_data);
    }

    #[test]
    #[ignore = "plays videos from youtube.com"]
    /// 真實播放：有配音音軌的影片，速度與音軌維持所選並帶到下一段。需要網絡與 WebView2，以 --ignored 執行。
    fn keeps_speed_and_audio_track() {
        const DUBBED: &str = "0e3GPea1Tyg";
        const NEXT: &str = "dQw4w9WgXcQ";
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全前提：只在本測試自己的執行緒／視窗上操作，見下行。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data = std::env::temp_dir().join(format!("westplay-youtube-gear-{}", std::process::id()));
        let stage = Stage::new(1280, 720).unwrap();
        let youtube = YouTube::start(&stage, 1280, 720, &user_data).unwrap();
        youtube.page_view.set_muted(true).unwrap();
        let mut last: Option<State> = None;
        let mut until = |video: &str, what: &str, seconds: u64, done: &dyn Fn(&State) -> bool| {
            let from = std::time::Instant::now();
            loop {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in youtube.take_reports() {
                    if let Report::State(state) = report {
                        last = Some(*state);
                    }
                }
                if last.as_ref().is_some_and(|s| s.video.as_deref() == Some(video) && done(s)) {
                    return last.clone().unwrap();
                }
                assert!(from.elapsed() < std::time::Duration::from_secs(seconds), "{what}: {last:?}");
            }
        };
        youtube.command(&Command::Load { video: DUBBED.into(), start: Some(30.0) }).unwrap();
        let state = until(DUBBED, "playing with its tracks", 45, &|s| s.state == 1 && s.audio_tracks.len() > 1);
        println!(
            "rates {:?}, tracks {:?}, playing {:?}",
            state.rates,
            state.audio_tracks.iter().map(|t| &t.name).collect::<Vec<_>>(),
            state.audio_track
        );
        assert!(state.rates.contains(&1.5) && state.audio_track.is_some());
        let other = state.audio_tracks.iter().find(|t| Some(&t.id) != state.audio_track.as_ref()).unwrap().clone();
        youtube.command(&Command::Rate { rate: 1.5 }).unwrap();
        youtube.command(&Command::AudioTrack { id: other.id.clone() }).unwrap();
        let state = until(DUBBED, "at 1.5x, in the other track", 20, &|s| {
            s.rate == 1.5 && s.audio_track.as_deref() == Some(other.id.as_str())
        });
        println!("now {} at {}", other.name, state.rate);
        youtube.command(&Command::Load { video: NEXT.into(), start: None }).unwrap();
        until(NEXT, "the next video at 1.5x", 45, &|s| s.state == 1 && s.rate == 1.5);
        youtube.close(&stage);
        crate::pump_messages();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&user_data);
    }

    #[test]
    #[ignore = "plays a video from youtube.com"]
    /// 真實播放：聲音經貨車揚聲器、按駕駛員頭部位置聽到。需要網絡與 WebView2，以 --ignored 執行。
    fn plays_through_the_trucks_speakers() {
        const VIDEO: &str = "5NV6Rdv1a3I";
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全前提：只在本測試自己的執行緒／視窗上操作，見下行。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data = std::env::temp_dir().join(format!("westplay-youtube-speakers-{}", std::process::id()));
        let stage = Stage::new(1280, 720).unwrap();
        let youtube = YouTube::start(&stage, 1280, 720, &user_data).unwrap();
        youtube.page_view.set_muted(true).unwrap();
        let head = Head { x: -0.683, y: 1.41, z: 0.384, heading: 0.0, pitch: 0.0 };
        youtube
            .cab(speakers::in_truck("vehicle.scania.s_2016"), head, false, 0.0, Equalizer::default(), false)
            .unwrap();
        youtube.command(&Command::Volume { percent: 100 }).unwrap();
        youtube.command(&Command::Load { video: VIDEO.into(), start: Some(40.0) }).unwrap();
        let listen = |seconds: u64| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
            let mut heard = Vec::new();
            let mut none = 0;
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in youtube.take_reports() {
                    if let Report::State(state) = report
                        && state.video.as_deref() == Some(VIDEO)
                        && state.state == 1
                    {
                        match state.cab_level {
                            Some(ears) => heard.push(ears),
                            None => none += 1,
                        }
                    }
                }
            }
            let average = |at: usize| heard.iter().map(|e| e[at]).sum::<f32>() / heard.len().max(1) as f32;
            let most = heard.iter().map(|e| e[2]).fold(0.0f32, f32::min);
            let ears = (!heard.is_empty()).then(|| [average(0), average(1), average(2)]);
            println!("  ears {ears:?}, the limiter at most {most:.1} dB ({} reports, {none} without)", heard.len());
            ears
        };
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_secs(45) && listen(1).is_none() {}
        let seat = listen(4).expect("the speakers' sound");
        assert!(seat[0] > 0.01 && seat[1] > 0.01, "silent: {seat:?}");
        assert!(seat[2] > -1.0, "the limiter at work from the seat: {seat:?}");
        youtube
            .cab(
                speakers::in_truck("vehicle.scania.s_2016"),
                Head { x: 0.95, y: 0.8, z: -0.2, ..head },
                false,
                0.0,
                Equalizer::default(),
                false,
            )
            .unwrap();
        listen(1);
        let right = listen(4).unwrap();
        assert!(right[1] > right[0] * 1.3, "leaning right: {right:?}");
        youtube
            .cab(
                speakers::in_truck("vehicle.scania.s_2016"),
                Head { x: -0.95, y: 0.8, z: -0.2, ..head },
                false,
                0.0,
                Equalizer::default(),
                false,
            )
            .unwrap();
        listen(1);
        let left = listen(4).unwrap();
        assert!(left[0] > left[1] * 1.3, "leaning left: {left:?}");
        youtube
            .cab(
                speakers::in_truck("vehicle.scania.s_2016"),
                Head { x: -0.95, y: 0.8, z: -0.2, ..head },
                true,
                0.0,
                Equalizer::default(),
                false,
            )
            .unwrap();
        listen(1);
        let outside = listen(4).unwrap();
        assert!(outside[0] + outside[1] < (left[0] + left[1]) * 0.6, "outside: {outside:?} after {left:?}");
        youtube
            .cab(
                speakers::in_truck("vehicle.scania.s_2016"),
                Head { x: -0.95, y: 0.8, z: -0.2, ..head },
                true,
                20.0,
                Equalizer::default(),
                false,
            )
            .unwrap();
        listen(1);
        let far = listen(4).unwrap();
        assert!(far[0] + far[1] < (outside[0] + outside[1]) * 0.5, "20 m out: {far:?} after {outside:?}");
        youtube
            .cab(
                speakers::in_truck("vehicle.scania.s_2016"),
                Head { x: -0.95, y: 0.8, z: -0.2, ..head },
                false,
                0.0,
                Equalizer::default(),
                false,
            )
            .unwrap();
        listen(1);
        youtube.command(&Command::Volume { percent: 10 }).unwrap();
        listen(1);
        let quiet = listen(4).unwrap();
        assert!(quiet[0] + quiet[1] < (left[0] + left[1]) * 0.4, "at 10 %: {quiet:?} after {left:?}");
        youtube.cab(speakers::in_truck("vehicle.man.tgx_2020"), head, false, 0.0, Equalizer::default(), false).unwrap();
        listen(1);
        assert_eq!(listen(3), None);
        youtube.close(&stage);
        crate::pump_messages();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&user_data);
    }

    #[test]
    #[ignore = "plays a video from youtube.com"]
    /// 真實播放：隱藏 WebView 靜音播放音樂影片，無廣告、無扣留等待。需要網絡與 WebView2，以 --ignored 執行。
    fn plays_a_video_with_no_ad_in_a_hidden_webview() {
        const VIDEO: &str = "2Vv-BfVoq4g";
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全前提：只在本測試自己的執行緒／視窗上操作，見下行。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data = std::env::temp_dir().join(format!("westplay-youtube-test-{}", std::process::id()));
        let stage = Stage::new(1280, 720).unwrap();
        let youtube = YouTube::start(&stage, 1280, 720, &user_data).unwrap();
        youtube.command(&Command::Volume { percent: 0 }).unwrap();
        youtube.command(&Command::Load { video: VIDEO.into(), start: None }).unwrap();
        let started = std::time::Instant::now();
        let mut playing = None;
        let mut ads = false;
        let mut last = None;
        let mut diagnosed = None;
        let mut loaded = None;
        while started.elapsed() < std::time::Duration::from_secs(45) && playing.is_none() {
            crate::pump_messages();
            std::thread::sleep(std::time::Duration::from_millis(20));
            for state in youtube.take_reports().into_iter().filter_map(|report| match report {
                Report::State(state) => Some(state),
                _ => None,
            }) {
                ads |= state.ad;
                if let Some(diag) = &state.diag {
                    diagnosed = Some(diag.to_string());
                }
                let seen = (state.video.clone(), state.title.clone(), state.state);
                if last.as_ref().map(|l: &State| (l.video.clone(), l.title.clone(), l.state)) != Some(seen) {
                    println!(
                        "{:>5.1} s  {:?} {:?} state {}",
                        started.elapsed().as_secs_f32(),
                        state.video,
                        state.title,
                        state.state
                    );
                }
                last = Some(*state.clone());
                let ours = state.video.as_deref() == Some(VIDEO) && state.title.contains("Perfect");
                if ours && loaded.is_none() {
                    loaded = Some(started.elapsed());
                }
                if ours && state.state == 1 && state.time > 1.0 {
                    playing = Some((started.elapsed(), state));
                }
            }
        }
        let (after, state) = playing.unwrap_or_else(|| panic!("not playing within 45 s; last: {last:?}"));
        let waited = after - loaded.unwrap();
        println!(
            "playing after {:.1} s ({:.1} s after it loaded): {}",
            after.as_secs_f32(),
            waited.as_secs_f32(),
            state.title
        );
        assert!(!ads, "an ad showed");
        println!("while loading: {}", diagnosed.as_deref().unwrap_or("nothing"));
        assert!(diagnosed.is_some_and(|diag| diag.starts_with("playability OK")), "no diagnosis while loading");
        assert!(state.diag.is_none(), "a diagnosis while playing");
        assert!(waited < std::time::Duration::from_secs(10), "held back for the ad: {waited:?}");
        assert_eq!(state.volume, 0.0);
        youtube.close(&stage);
        crate::pump_messages();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&user_data);
    }

    #[test]
    #[ignore = "asks youtube.com"]
    /// cookie 同意在首頁之前已按全部拒絕作答並保留。以 --ignored 執行。
    fn answers_youtubes_cookie_consent_before_it_asks() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全前提：只在本測試自己的執行緒／視窗上操作，見下行。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data = std::env::temp_dir().join(format!("westplay-youtube-consent-{}", std::process::id()));
        let stage = Stage::new(1280, 720).unwrap();
        let youtube = YouTube::start(&stage, 1280, 720, &user_data).unwrap();
        let started = std::time::Instant::now();
        let mut cookie = String::new();
        while started.elapsed() < std::time::Duration::from_secs(30) {
            crate::pump_messages();
            std::thread::sleep(std::time::Duration::from_millis(200));
            let said = youtube
                .view
                .evaluate(
                    "location.hostname + ' ' + (document.cookie.split('; ').find((c) => c.startsWith('SOCS=')) ?? '')",
                )
                .unwrap_or_default();
            if said.contains("www.youtube.com") && started.elapsed() > std::time::Duration::from_secs(8) {
                cookie = said;
                break;
            }
        }
        println!("{cookie}");
        youtube.close(&stage);
        crate::pump_messages();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&user_data);
        assert!(cookie.contains("SOCS=CAE="), "the consent's answer: {cookie}");
    }

    #[test]
    #[ignore = "plays a video from youtube.com"]
    /// YouTube 播放前警告的影片，照樣播放。以 --ignored 執行。
    fn plays_a_video_youtube_warns_about() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全前提：只在本測試自己的執行緒／視窗上操作，見下行。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let video = std::env::var("WESTPLAY_YOUTUBE_WARNED").unwrap_or_else(|_| "kzOXY8Kj_xc".to_owned());
        let user_data = std::env::temp_dir().join(format!("westplay-youtube-warned-{}", std::process::id()));
        let stage = Stage::new(1280, 720).unwrap();
        let youtube = YouTube::start(&stage, 1280, 720, &user_data).unwrap();
        youtube.command(&Command::Volume { percent: 0 }).unwrap();
        youtube.command(&Command::Load { video: video.clone(), start: None }).unwrap();
        let started = std::time::Instant::now();
        let mut playing = false;
        let mut diagnosed = None;
        while started.elapsed() < std::time::Duration::from_secs(45) && !playing {
            crate::pump_messages();
            std::thread::sleep(std::time::Duration::from_millis(20));
            for report in youtube.take_reports() {
                if let Report::State(state) = report {
                    if let Some(diag) = &state.diag {
                        diagnosed = Some(diag.to_string());
                    }
                    playing |= state.video.as_deref() == Some(video.as_str()) && state.state == 1 && state.time > 1.0;
                }
            }
        }
        println!("after {:.1} s: playing {playing}; while loading: {diagnosed:?}", started.elapsed().as_secs_f32());
        youtube.close(&stage);
        crate::pump_messages();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&user_data);
        assert!(playing, "not playing within 45 s");
    }

    #[test]
    #[ignore = "plays videos from youtube.com"]
    /// 真實播放：第一段與下一段影片的畫面都填滿頁面。需要網絡與 WebView2，以 --ignored 執行。
    fn fills_the_page_on_the_next_video() {
        const FIRST: &str = "dQw4w9WgXcQ";
        const NEXT: &str = "5NV6Rdv1a3I";
        const LOOK: &str = r#"JSON.stringify({
            sheet: [...document.querySelectorAll('style')].some((s) => s.textContent.includes('westplay-crop')),
            player: (() => { const p = document.getElementById('movie_player'); if (!p) return null;
                const r = p.getBoundingClientRect(); return { box: [r.x, r.y, r.width, r.height], class: p.className }; })(),
            videos: [...document.querySelectorAll('video')].map((v) => { const r = v.getBoundingClientRect();
                const c = getComputedStyle(v); return { box: [r.x, r.y, r.width, r.height], class: v.className,
                inline: v.getAttribute('style'), position: c.position, transform: c.transform, fit: c.objectFit,
                parent: v.parentElement?.className, src: !!v.src, paused: v.paused }; }),
            path: location.pathname,
            miniplayer: !!document.querySelector('ytd-miniplayer[active], ytd-miniplayer[enabled]'),
            // Around the player: what makes `position: fixed` its box's instead of the page's.
            holders: (() => { const out = []; let e = document.getElementById('movie_player')?.parentElement;
                while (e && e !== document.documentElement) { const c = getComputedStyle(e);
                    if (c.transform !== 'none' || c.contain !== 'none' || c.filter !== 'none' || c.willChange !== 'auto')
                        out.push({ tag: e.tagName, id: e.id, class: e.className, transform: c.transform, contain: c.contain,
                            filter: c.filter, willChange: c.willChange });
                    e = e.parentElement; } return out; })(),
        })"#;
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // 安全前提：只在本測試自己的執行緒／視窗上操作，見下行。
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let user_data = std::env::temp_dir().join(format!("westplay-youtube-next-{}", std::process::id()));
        let stage = Stage::new(1280, 720).unwrap();
        let youtube = YouTube::start(&stage, 1280, 720, &user_data).unwrap();
        youtube.command(&Command::Volume { percent: 0 }).unwrap();
        let mut last: Option<State> = None;
        let mut until = |video: &str, seconds: u64| {
            let from = std::time::Instant::now();
            loop {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
                for report in youtube.take_reports() {
                    if let Report::State(state) = report {
                        last = Some(*state);
                    }
                }
                if last.as_ref().is_some_and(|s| s.video.as_deref() == Some(video) && s.state == 1 && s.time > 3.0) {
                    let state = last.clone().unwrap();
                    assert_eq!(state.picture, None, "{video}: said not over the page while it is");
                    return state;
                }
                assert!(from.elapsed() < std::time::Duration::from_secs(seconds), "{video}: {last:?}");
            }
        };
        let look = |what: &str| {
            let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
            let into = seen.clone();
            youtube.page_view.run_script(LOOK, move |json| *into.borrow_mut() = Some(json)).unwrap();
            while seen.borrow().is_none() {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let json = seen.borrow_mut().take().unwrap();
            let said: String = serde_json::from_str(&json).unwrap();
            println!("{what}: {said}");
            serde_json::from_str::<serde_json::Value>(&said).unwrap()
        };
        let fills = |seen: &serde_json::Value| {
            seen["videos"].as_array().unwrap().iter().filter(|v| v["src"] == true).all(|v| {
                let b: Vec<f64> = v["box"].as_array().unwrap().iter().map(|n| n.as_f64().unwrap()).collect();
                b[0].abs() < 1.0 && b[1].abs() < 1.0 && (b[2] - 1280.0).abs() < 1.0 && (b[3] - 720.0).abs() < 1.0
            })
        };
        let wait = |seconds: u64| {
            let from = std::time::Instant::now();
            while from.elapsed() < std::time::Duration::from_secs(seconds) {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let show = |width: u32, height: u32| {
            youtube.command(&Command::Show { x: 0.0, y: 0.0, width, height, crop: false }).unwrap();
        };
        show(1280, 720);
        youtube.command(&Command::Load { video: FIRST.into(), start: None }).unwrap();
        until(FIRST, 45);
        let first = look("the first video");
        youtube.command(&Command::Load { video: NEXT.into(), start: None }).unwrap();
        until(NEXT, 45);
        let next = look("the next video");
        show(400, 225);
        wait(2);
        show(1280, 720);
        youtube.command(&Command::Load { video: FIRST.into(), start: None }).unwrap();
        until(FIRST, 45);
        let back = look("after Now Playing, the next video");
        for video in ["kJQP7kiw5Fk", "9bZkp7q19f0"] {
            youtube.command(&Command::Load { video: video.into(), start: None }).unwrap();
            wait(1);
        }
        youtube.command(&Command::Load { video: NEXT.into(), start: None }).unwrap();
        until(NEXT, 45);
        let skipped = look("skipped through, the next video");
        youtube.command(&Command::Seek { seconds: 10_000.0 }).unwrap();
        wait(6);
        look("at the end of a video");
        youtube.command(&Command::Load { video: FIRST.into(), start: None }).unwrap();
        until(FIRST, 45);
        let ended = look("after one ended, the next video");
        let small = "document.head.appendChild(Object.assign(document.createElement('style'), { textContent: \
            '#movie_player video { width: 640px !important; height: 360px !important; }' })); true";
        youtube.page_view.run_script(small, |_| {}).unwrap();
        let from = std::time::Instant::now();
        let said = loop {
            crate::pump_messages();
            std::thread::sleep(std::time::Duration::from_millis(20));
            let picture = youtube.take_reports().into_iter().find_map(|report| match report {
                Report::State(state) => state.picture,
                _ => None,
            });
            if let Some(picture) = picture {
                break picture;
            }
            assert!(from.elapsed() < std::time::Duration::from_secs(10), "a small picture not said");
        };
        println!("said small: {said}");
        assert!(said.contains("640x360"), "{said}");
        youtube.close(&stage);
        crate::pump_messages();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&user_data);
        for (seen, what) in
            [(&first, "first"), (&next, "next"), (&back, "back"), (&skipped, "skipped"), (&ended, "ended")]
        {
            assert!(fills(seen), "{what}: the video doesn't fill the page");
        }
    }

    /// 補充邊界：權杖與圖片主機的形狀、矩形收進單像素畫面、速度上下限。
    #[test]
    fn extra_boundary_checks() {
        assert!(is_token("") && is_token("EvgCEgtldHMy-_%3D") && !is_token("no spaces"));
        assert!(!is_token(&"a".repeat(4097)) && is_token(&"a".repeat(4096)));
        assert!(is_youtube_image("https://i9.ytimg.com/vi/x/hq.jpg"));
        assert!(!is_youtube_image("http://i.ytimg.com/vi/x/hq.jpg"));
        assert!(!is_youtube_image("https://i.ytimg.com.evil.example/x.jpg"));
        assert_eq!(within((1, 1), 5.0, 5.0, 0, 0), (0.0, 0.0, 1, 1));
        assert!(Command::Rate { rate: 0.25 }.acceptable() && Command::Rate { rate: 2.0 }.acceptable());
        assert!(!Command::Rate { rate: f32::NAN }.acceptable());
        assert!(!looks_like_playlist_id("P") && looks_like_playlist_id("WL"));
        assert!(!looks_like_track_id("") && looks_like_track_id("a.en"));
    }
}

