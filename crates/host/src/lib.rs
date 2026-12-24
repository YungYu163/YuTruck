//! 主機端總調度：以離屏 WebView2 繪製駕駛室頁面，畫面經擷取管線交給遊戲外掛程式。
//!
//! [`run`] 獨佔一條 STA 執行緒：泵送視窗訊息、維持擷取管線、轉發遙測與各播放器狀態，
//! 並持續更新主機心跳。開啟次序、計時與釋放次序都是行為的一部分，改動時須逐項核對。

#[macro_use]
pub mod log;
mod apple_music;
pub mod browser;
mod brightness;
mod camera;
mod capture;
mod cursor;
pub mod customize;
pub mod fitted;
mod game_settings;
mod gpu;
pub mod graphics;
mod handover;
mod lyrics;
mod map_process;
pub mod maps;
mod performance;
mod planner;
mod play_log;
mod player;
mod pointer;
pub mod route;
mod route_change;
#[cfg(test)]
mod gpu_contention;
pub mod settings;
mod signin;
pub mod speakers;
mod spotify;
pub mod startup;
mod typing;
mod webview;
mod worker;
mod youtube;
mod youtube_music;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use yestplay_shared::{BridgeMapping, JobInfo, Keybind, Telemetry, TruckInfo, screen_layouts};
use windows::Win32::Foundation::LUID;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage};

use capture::Capture;
use gpu::{Gpu, SharedFrame};
use player::{PartSpeakers, Player, PlayerWatch};
use pointer::Pointer;
use route::{RouteUpdate, RouteWatch};
use settings::SharedSettings;
use webview::{OffscreenWebView, Stage};
use yestplay_mapdata::junctions::Turn;

pub use webview::{Error, wait_for_browsers};

pub use yestplay_shared::{SCREEN_HEIGHT, SCREEN_WIDTH};

pub const TEST_PAGE: &str = include_str!("test_page.html");

/// 駕駛室頁面的來源：網址、內嵌 HTML，或經虛擬主機提供的已建置資料夾。
#[derive(Clone)]
pub enum Content {
    Url(String),
    Html(String),
    Folder {
        root: PathBuf,
        page: String,
    },
}

/// 主機健康狀態，約每秒向伴隨視窗報告一次，開關狀態變化時亦即時報告。
#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub webview_version: String,
    pub adapter: Option<String>,
    pub cab_adapter: Option<String>,
    pub game_adapter: Option<String>,
    pub adapters: Vec<graphics::Adapter>,
    pub frames_per_second: u64,
    pub dropped_total: u64,
    pub game_connected: bool,
    pub game: Option<yestplay_setup::game::Kind>,
    pub screen_drawing: bool,
    pub truck_supported: Option<bool>,
    pub coach_speakers: Option<u32>,
    pub game_elevated: bool,
    pub yestplay_open: Option<bool>,
    pub youtube_signed_in: Option<bool>,
    pub youtube_signing_in: bool,
    pub spotify_signed_in: Option<bool>,
    pub spotify_signing_in: bool,
    pub apple_music_signed_in: Option<bool>,
    pub apple_music_signing_in: bool,
    pub map: maps::MapStatus,
    pub map_folder: Option<String>,
    pub map_built: Option<u64>,
    pub profile_maps: Vec<maps::ProfileMap>,
    pub error: Option<String>,
}

/// 伴隨視窗對三個音樂服務的登入、登出或查詢請求，可由任何執行緒提出。
#[derive(Debug, Default)]
pub struct AccountRequests {
    pub youtube: AccountRequest,
    pub spotify: AccountRequest,
    pub apple_music: AccountRequest,
}

/// 單一服務最新一個尚未處理的請求；新請求會取代舊請求。
#[derive(Debug, Default)]
pub struct AccountRequest(AtomicU8);

/// 伴隨視窗要求服務做的事：登入、登出，或只啟動以確認登入狀態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountAction {
    SignIn,
    SignOut,
    Check,
}

impl AccountRequest {
    const NONE: u8 = 0;
    const SIGN_IN: u8 = 1;
    const SIGN_OUT: u8 = 2;
    const CHECK: u8 = 3;

    pub fn request(&self, wanted: AccountAction) {
        let code = match wanted {
            AccountAction::SignIn => Self::SIGN_IN,
            AccountAction::SignOut => Self::SIGN_OUT,
            AccountAction::Check => Self::CHECK,
        };
        self.0.store(code, Ordering::Release);
    }

    pub fn take(&self) -> Option<AccountAction> {
        match self.0.swap(Self::NONE, Ordering::AcqRel) {
            Self::SIGN_IN => Some(AccountAction::SignIn),
            Self::SIGN_OUT => Some(AccountAction::SignOut),
            Self::CHECK => Some(AccountAction::Check),
            _ => None,
        }
    }
}

/// 伴隨視窗要求在貨車螢幕開啟或關閉車機的請求，可由任何執行緒提出。
#[derive(Debug, Default)]
pub struct OpenRequest(AtomicU8);

impl OpenRequest {
    const NONE: u8 = 0;
    const CLOSE: u8 = 1;
    const OPEN: u8 = 2;

    pub fn request(&self, should_open: bool) {
        let code = match should_open {
            true => Self::OPEN,
            false => Self::CLOSE,
        };
        self.0.store(code, Ordering::Release);
    }

    pub fn take(&self) -> Option<bool> {
        match self.0.swap(Self::NONE, Ordering::AcqRel) {
            Self::OPEN => Some(true),
            Self::CLOSE => Some(false),
            _ => None,
        }
    }
}

/// 主機啟動所需的全部輸入、共享狀態與回呼。
pub struct Config {
    pub width: u32,
    pub height: u32,
    pub content: Content,
    pub data_dir: PathBuf,
    pub open_request: Arc<OpenRequest>,
    pub accounts: Arc<AccountRequests>,
    pub on_status: Box<dyn FnMut(&Status) + Send>,
    pub settings: Arc<SharedSettings>,
    pub on_settings: Box<dyn FnMut(&settings::Settings) + Send>,
    pub customize_changed: Arc<std::sync::atomic::AtomicU64>,
    pub game: Arc<maps::SetUpGame>,
    pub map_builder: Option<PathBuf>,
}

// 擷取管線：GPU 與擷取器；欄位次序決定釋放次序，不要隨意調換。
struct Pipeline {
    gpu: Gpu,

    capture: Capture,
}

// ---- 主迴圈共用小工具 ----

fn send_page(cab_view: &OffscreenWebView, text: &str) {
    let _ = cab_view.post_json(text);
}

fn report_health(host_cfg: &mut Config, health: &Status) {
    (host_cfg.on_status)(health);
}

fn save_settings(host_cfg: &mut Config, current: &settings::Settings) {
    host_cfg.settings.set(current.clone());
    (host_cfg.on_settings)(current);
}

fn json_text(value: serde_json::Value) -> String {
    value.to_string()
}

fn log_player_closed(closed_line: &str, failed_line: &str, with_game: bool, log: &mut play_log::PlayLog) {
    match with_game {
        true => log!("{closed_line}"),
        false => log!("{failed_line}"),
    }
    if let Some(line) = log.heard(None) {
        log!("{line}");
    }
}

fn open_cabin_page(cab_view: &OffscreenWebView, content: &Content) -> Result<(), Error> {
    match content {
        Content::Url(url) => Ok(cab_view.navigate(url)?),
        Content::Html(html) => Ok(cab_view.navigate_to_string(html)?),
        Content::Folder { root, page } => {
            cab_view.map_folder("yestplay.cabin", root)?;
            Ok(cab_view.navigate(&format!("https://yestplay.cabin/{page}"))?)
        }
    }
}

fn meter_host(content: &Content) -> String {
    match content {
        Content::Url(url) => performance::host_of(url).unwrap_or_default(),
        Content::Html(_) => String::new(),
        Content::Folder { .. } => "yestplay.cabin".to_string(),
    }
}

fn expose_folder(cab_view: &OffscreenWebView, host_name: &str, folder: &std::path::Path) -> Result<(), Error> {
    let _ = std::fs::create_dir_all(folder);
    Ok(cab_view.map_folder_to_any_page(host_name, folder)?)
}

fn flush_cursor(
    frame_pipe: Option<&Pipeline>,
    page_box: &yestplay_shared::PagePlace,
    cursor_art: &mut cursor::Cursor,
    cursor_on_light: &mut Option<bool>,
    cab_view: &OffscreenWebView,
    cursor_mode_told: &mut Option<bool>,
) {
    if let Some(pipe) = frame_pipe {
        let placement = cursor::Placement {
            left: page_box.left as f32,
            top: page_box.top as f32,
            squeeze: page_box.rows as f32 / page_box.height.max(1) as f32,
        };
        pipe.capture.flush(cursor_art.look(Instant::now()), placement);
        if let Some(light) = pipe.capture.light_under()
            && *cursor_on_light != Some(light)
        {
            *cursor_on_light = Some(light);
            cursor_art.set_light(light, Instant::now());
        }
    }
    let drawn = frame_pipe.is_some_and(|pipe| pipe.capture.draws_cursor());
    if *cursor_mode_told != Some(drawn) {
        *cursor_mode_told = Some(drawn);
        send_page(cab_view, &cursor_message(drawn));
    }
}

fn handle_account_requests(
    host_cfg: &Config,
    stage: &Stage,
    yt_player: &mut Option<youtube::YouTube>,
    ytm_player: &mut Option<youtube_music::YouTubeMusic>,
    sp_player: &mut Option<spotify::Spotify>,
    am_player: &mut Option<apple_music::AppleMusic>,
) {
    if let Some(action) = host_cfg.accounts.youtube.take()
        && let Some(player_ref) = start_youtube(yt_player, stage, host_cfg)
    {
        match action {
            AccountAction::SignIn => drop(player_ref.command(&youtube::Command::SignIn)),
            AccountAction::SignOut => {
                let _ = player_ref.command(&youtube::Command::SignOut);
                if let Some(music) = &*ytm_player {
                    let _ = music.reload();
                }
            }
            AccountAction::Check => {}
        }
    }
    if let Some(action) = host_cfg.accounts.spotify.take()
        && let Some(player_ref) = start_spotify(sp_player, stage, host_cfg)
    {
        let _ = player_ref.command(&match action {
            AccountAction::SignIn => spotify::Command::SignIn,
            AccountAction::SignOut => spotify::Command::SignOut,
            AccountAction::Check => spotify::Command::Start,
        });
    }
    if let Some(action) = host_cfg.accounts.apple_music.take()
        && let Some(player_ref) = start_apple_music(am_player, stage, host_cfg)
    {
        let _ = player_ref.command(&match action {
            AccountAction::SignIn => apple_music::Command::SignIn,
            AccountAction::SignOut => apple_music::Command::SignOut,
            AccountAction::Check => apple_music::Command::Start,
        });
    }
}

fn apply_settings(
    host_cfg: &mut Config,
    game_bridge: &BridgeMapping,
    cab_view: &OffscreenWebView,
    gpu_list: &mut Vec<graphics::Adapter>,
    picked_gpu: &mut Option<String>,
    health: &mut Status,
    frame_pipe: Option<&Pipeline>,
    pointer_tracker: &mut Pointer,
) {
    let graphics_choice = host_cfg.settings.get().graphics;
    if graphics_choice.gpu != *picked_gpu {
        *picked_gpu = graphics_choice.gpu;
        *gpu_list = graphics::adapters();
        health.adapters = gpu_list.clone();
    }
    if let Some(pipe) = frame_pipe {
        pipe.capture.set_frame_rate(host_cfg.settings.get().screen.frame_rate.fps());
    }
    let interaction = host_cfg.settings.get().interaction;
    pointer_tracker.set_sensitivity(interaction.sensitivity.get());
    let host_block = &game_bridge.bridge().host;
    host_block.interaction_key.store(interaction.key.virtual_key(), Ordering::Release);
    let toggle = interaction.mode == settings::InteractionMode::Toggle;
    host_block.interaction_toggle.store(u32::from(toggle), Ordering::Release);
    for (slot, value) in host_block.keybinds.iter().zip(host_cfg.settings.get().keybinds.bridge_values()) {
        slot.store(value, Ordering::Release);
    }
    host_block
        .ime_choice
        .store(host_cfg.settings.get().input_method.bridge_code(), Ordering::Release);
    send_page(cab_view, &settings_message(&host_cfg.settings.get()));
}

fn forward_keybinds<const N: usize>(
    game_bridge: &BridgeMapping,
    cab_view: &OffscreenWebView,
    press_seen: &mut [u32; N],
    hold_seen: &mut [u32; N],
) {
    for bind in Keybind::ALL {
        let plugin_block = &game_bridge.bridge().plugin;
        for (counts, told, held) in [
            (&plugin_block.keybind_presses, &mut *press_seen, false),
            (&plugin_block.keybind_holds, &mut *hold_seen, true),
        ] {
            let count = counts[bind as usize].load(Ordering::Acquire);
            let fresh = count.wrapping_sub(told[bind as usize]);
            told[bind as usize] = count;
            if fresh <= MOST_KEYBIND_PRESSES {
                for _ in 0..fresh {
                    send_page(cab_view, &keybind_message(bind, held));
                }
            }
        }
    }
}

fn forward_typing(
    game_bridge: &BridgeMapping,
    cab_view: &OffscreenWebView,
    typing_seen: &mut Option<yestplay_shared::TypingState>,
) {
    let typing_block = &game_bridge.bridge().typing;
    let typed: Vec<u32> = std::iter::from_fn(|| typing_block.keys.pop()).collect();
    if let Some(msg_text) = typing::typed_message(&typed, typing::clipboard_text) {
        send_page(cab_view, &msg_text);
    }
    let state_now = yestplay_shared::TypingState::from_code(typing_block.state.load(Ordering::Acquire));
    if *typing_seen != Some(state_now) {
        *typing_seen = Some(state_now);
        send_page(cab_view, &typing::state_message(state_now));
    }
}

fn forward_nearby(
    game_bridge: &BridgeMapping,
    cab_view: &OffscreenWebView,
    under_tmp: bool,
    nearby_frame_sent: &mut Option<u64>,
    nearby_sent_at: &mut Instant,
) {
    if nearby_sent_at.elapsed() < NEARBY_POST_EVERY {
        return;
    }
    *nearby_sent_at = Instant::now();
    let nearby = match under_tmp {
        true => game_bridge.bridge().plugin.nearby.read(),
        false => None,
    };
    let frame = nearby.as_ref().map(|snapshot| snapshot.frame).filter(|&frame| frame != 0);
    if frame != *nearby_frame_sent {
        *nearby_frame_sent = frame;
        send_page(cab_view, &nearby_message(nearby.as_ref().filter(|_| frame.is_some())));
    }
}

/// 運行主機直至 `stop_flag` 被設定；呼叫執行緒即成為 WebView2 的 UI 執行緒。
pub fn run(mut host_cfg: Config, stop_flag: Arc<AtomicBool>) -> Result<(), Error> {
    startup::mark("host: started");
    // 安全：此執行緒首次使用 COM 前初始化一次，WebView2 需要單執行緒套間。

    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let game_bridge = Arc::new(BridgeMapping::open()?);
    let host_block = &game_bridge.bridge().host;
    host_block.pid.store(std::process::id(), Ordering::Release);
    startup::mark("host: game bridge open");

    // 先決定繪製 GPU，再建立駕駛室瀏覽器；次序影響 WebView2 的啟動參數。
    let stage = Stage::new(host_cfg.width, host_cfg.height)?;

    let mut gpu_list = graphics::adapters();
    let mut picked_gpu = host_cfg.settings.get().graphics.gpu;
    let cab_luid = graphics::choose(picked_gpu.as_deref(), game_adapter(&game_bridge), None, &gpu_list);
    webview::draw_on(cab_luid.map(graphics::browser_argument));
    if let Some(luid) = cab_luid {
        log!("the cab is drawn on {}", graphics::name_of(luid, &gpu_list).unwrap_or_default());
    }
    let cab_view = cab_webview(&stage, host_cfg.width, host_cfg.height, &host_cfg.data_dir.join("webview2"))?;
    stage.add(&cab_view, true)?;
    startup::mark("host: cabin browser (WebView2) ready");
    open_cabin_page(&cab_view, &host_cfg.content)?;
    startup::mark("host: cabin page requested");

    let mut cost_meter = performance::Meter::new(meter_host(&host_cfg.content));

    // 地圖與自訂素材資料夾經虛擬主機提供給頁面。
    let maps_folder = host_cfg.data_dir.join("maps");
    expose_folder(&cab_view, "yestplay.maps", &maps_folder)?;

    let custom_folder = host_cfg.data_dir.join(customize::FOLDER);
    expose_folder(&cab_view, "yestplay.customize", &custom_folder)?;
    let (custom_tx, custom_rx) = std::sync::mpsc::channel::<String>();
    let mut custom_version_sent: Option<u64> = None;
    let mut custom_cached: Option<String> = None;
    let map_monitor = maps::MapWatch::start(
        maps_folder.clone(),
        host_cfg.game.clone(),
        host_cfg.settings.clone(),
        host_cfg.map_builder.clone(),
    );
    let mut map_displayed: (Option<String>, Option<u64>) = (None, None);
    let mut health = Status {
        webview_version: cab_view.version.clone(),
        cab_adapter: cab_luid.and_then(|luid| graphics::name_of(luid, &gpu_list)),
        adapters: gpu_list.clone(),
        ..Default::default()
    };

    // 以下為主迴圈的全部狀態；宣告次序同時決定結束時的釋放次序，不要隨意搬動。
    let mut frame_pipe: Option<Pipeline> = None;
    let mut generation_seq = 0u32;
    let mut checked_at = Instant::now() - Duration::from_secs(10);
    let mut stats_at = Instant::now();
    let mut telemetry_sent_at = Instant::now();

    let mut nearby_frame_sent: Option<u64> = None;
    let mut nearby_sent_at = Instant::now();
    let mut telemetry_seen: Option<Telemetry> = None;
    let mut truck_seen: Option<TruckInfo> = None;
    let mut job_seen: Option<JobInfo> = None;
    let mut layout_seen: Option<u32> = None;

    let mut menu_tracker = camera::MenuGone::default();
    let mut menu_vanished = false;

    let mut outside_before = false;

    let mut tone = host_cfg.settings.get().sound.playing();

    let mut spectrum_on = false;

    let mut light_level = 1.0;

    let mut page_box = yestplay_shared::PagePlace {
        left: 0,
        top: 0,
        width: host_cfg.width,
        rows: host_cfg.height,
        height: host_cfg.height,
    };
    let mut pointer_tracker = Pointer::new(host_cfg.width, host_cfg.height);

    let mut cursor_art = cursor::Cursor::new(Instant::now());
    let mut cursor_mode_told: Option<bool> = None;

    let mut cursor_on_light: Option<bool> = None;

    let save_monitor = PlayerWatch::start(game_bridge.clone());

    let mut fitted_speakers: Option<PartSpeakers> = None;

    let mut coach_speaker_sets: Option<(Vec<speakers::Speaker>, Vec<speakers::Speaker>)> = None;
    let mut save_messages: Vec<String> = Vec::new();

    let route_monitor = RouteWatch::start(game_bridge.clone(), map_monitor.played.clone());

    let mut route_id_seen: Option<u32> = None;
    let (mut route_cached, mut paths_cached, mut next_cached): (
        Option<String>,
        Option<String>,
        Option<String>,
    ) = (None, None, None);

    let mut window_shown = true;

    let mut process_running = false;

    let (mut elevated_checked_pid, mut runs_elevated) = (0, false);

    let mut under_tmp = false;
    let mut tmp_checked_at = Instant::now() - TRUCKERSMP_CHECK_EVERY;

    let mut tmp_game: Option<yestplay_setup::game::Kind> = None;

    let mut route_requests = route_change::RouteChanges::default();

    let mut route_planner = planner::Planner::start();
    let mut handover_state: Option<Following> = None;

    let mut route_node_uids: Option<Vec<u64>> = None;

    let mut route_via_uids: Vec<u64> = Vec::new();
    let mut kept_vias: Vec<u64> = Vec::new();
    let mut stops_cached: Option<String> = None;

    let mut typing_seen: Option<yestplay_shared::TypingState> = None;

    let mut yt_player: Option<youtube::YouTube> = None;

    let mut camera_tracker = camera::Camera::default();
    let mut game_prefs = game_settings::GameSettings::new();
    let mut yt_cached: Option<String> = None;

    let mut yt_account_cached: Option<String> = None;

    let mut yt_was_playing = false;

    let mut yt_picture_seen: Option<(Option<String>, String)> = None;

    let mut yt_log = play_log::PlayLog::new("youtube");

    let mut yt_stuck = play_log::Stuck::default();
    let mut sp_log = play_log::PlayLog::new("spotify");
    let mut am_log = play_log::PlayLog::new("apple music");
    let mut ytm_log = play_log::PlayLog::new("youtube music");

    let mut sp_player: Option<spotify::Spotify> = None;
    let mut sp_state: Option<spotify::State> = None;
    let mut sp_signing_in = false;

    let (mut yt_window_open, mut yt_confirming) = (false, false);
    let mut sp_confirming = false;
    let mut sp_playback_cached: Option<String> = None;

    let mut am_player: Option<apple_music::AppleMusic> = None;
    let mut am_state: Option<apple_music::State> = None;
    let (mut am_window_open, mut am_confirming) = (false, false);
    let mut am_playback_cached: Option<String> = None;

    let mut ytm_player: Option<youtube_music::YouTubeMusic> = None;
    let mut ytm_state: Option<youtube_music::State> = None;
    let (mut ytm_window_open, mut ytm_confirming) = (false, false);
    let mut ytm_playback_cached: Option<String> = None;

    let mut settings_applied_gen = None;

    let mut press_counts_seen =
        game_bridge.bridge().plugin.keybind_presses.each_ref().map(|count| count.load(Ordering::Acquire));
    let mut hold_counts_seen = game_bridge.bridge().plugin.keybind_holds.each_ref().map(|count| count.load(Ordering::Acquire));
    let mut frames_seen = 0;

    let mut startup_unfinished = true;
    let screen_frame_at_start = game_bridge.bridge().plugin.screen_frame.load(Ordering::Relaxed);

    let mut browser_exited = false;
    let mut gpu_switched = false;
    let mut heartbeat_watch = Liveness::default();
    // 主迴圈：每一圈先泵訊息、更新心跳，再依固定次序處理各子系統。
    while !stop_flag.load(Ordering::Relaxed) {
        pump_messages();
        host_block.heartbeat.fetch_add(1, Ordering::Release);

        let mut close_players = false;

        flush_cursor(
            frame_pipe.as_ref(),
            &page_box,
            &mut cursor_art,
            &mut cursor_on_light,
            &cab_view,
            &mut cursor_mode_told,
        );

        match cab_view.take_failure() {
            Some(webview::Failure::Page) => {
                startup::mark("host: the cabin page's process failed; reloading it");
                if let Err(e) = cab_view.reload() {
                    health.error = Some(format!("the cabin page couldn't be reloaded: {e}"));
                    report_health(&mut host_cfg, &health);
                }
            }
            Some(webview::Failure::Browser) => {
                browser_exited = true;
                break;
            }
            None => {}
        }
        if startup_unfinished {
            startup_unfinished = log_startup(&game_bridge, frame_pipe.as_ref(), screen_frame_at_start);
        }

        host_block.screen_enabled.store(1, Ordering::Release);
        if let Some(open) = host_cfg.open_request.take() {
            send_page(&cab_view, &yestplay_message(open));
        }

        handle_account_requests(&host_cfg, &stage, &mut yt_player, &mut ytm_player, &mut sp_player, &mut am_player);

        // 每 200 毫秒檢查遊戲程序、GPU 與擷取管線；統計與狀態報告每秒一次。
        if checked_at.elapsed() >= Duration::from_millis(200) {
            checked_at = Instant::now();

            let shown = is_shown(game_bridge.bridge().plugin.pid.load(Ordering::Relaxed));
            if shown != window_shown {
                window_shown = shown;
                send_page(&cab_view, &game_shown_message(shown));
            }
            let running = is_running(game_bridge.bridge().plugin.pid.load(Ordering::Relaxed));
            if running != process_running {
                process_running = running;
                if !running {
                    close_players = true;
                    log!("the game closed: its web players are closed");
                }
                send_page(&cab_view, &game_message(running));
            }
            let pid = game_bridge.bridge().plugin.pid.load(Ordering::Relaxed);
            if pid != elevated_checked_pid {
                elevated_checked_pid = pid;
                runs_elevated = is_elevated(pid);
                if runs_elevated {
                    log!("the game runs as administrator: YestPlay can't read its route or guidance");
                }
            }
            let under_truckersmp = if !running {
                false
            } else if under_tmp || tmp_checked_at.elapsed() < TRUCKERSMP_CHECK_EVERY {
                under_tmp
            } else {
                tmp_checked_at = Instant::now();
                has_module(pid, TRUCKERSMP_MODULES)
            };
            let game_kind = yestplay_setup::game::Kind::of_bridge(game_bridge.bridge().plugin.game.load(Ordering::Relaxed));
            if under_truckersmp != under_tmp || (under_tmp && game_kind != tmp_game) {
                if under_truckersmp != under_tmp {
                    log!("TruckersMP: {}", if under_truckersmp { "the game runs under it" } else { "not running" });
                }
                under_tmp = under_truckersmp;
                tmp_game = game_kind;
                send_page(&cab_view, &truckersmp_message(under_tmp, tmp_game));
            }
            let wanted = game_adapter(&game_bridge);
            health.game_adapter = wanted.and_then(|luid| graphics::name_of(luid, &gpu_list));

            let cab_wanted = graphics::choose(picked_gpu.as_deref(), wanted, cab_luid, &gpu_list);
            if let (Some(now), Some(next)) = (cab_luid, cab_wanted)
                && !graphics::same(now, next)
            {
                let name = graphics::name_of(next, &gpu_list).unwrap_or_default();
                log!("the cab moves to {name}");
                gpu_switched = true;
                break;
            }
            let needs_rebuild = match &frame_pipe {
                None => true,
                Some(p) => p.capture.broken() || wanted.is_some_and(|luid| !same_luid(luid, p.gpu.luid)),
            };
            if needs_rebuild {
                host_block.frame_generation.store(0, Ordering::Release);
                frame_pipe = None;
                generation_seq = generation_seq.wrapping_add(1);
                let generation = ((std::process::id() & 0x00ff_ffff) << 8) | (generation_seq & 0xff);
                match build_pipeline(&host_cfg, &stage, &game_bridge, wanted, generation) {
                    Ok(built) => {
                        startup::mark(if wanted.is_some() {
                            "host: capturing for the game's GPU"
                        } else {
                            "host: capturing (game not seen yet)"
                        });
                        host_block.frame_width.store(host_cfg.width, Ordering::Relaxed);
                        host_block.frame_height.store(host_cfg.height, Ordering::Relaxed);
                        host_block.frame_generation.store(generation, Ordering::Release);
                        health.adapter = Some(built.gpu.adapter_name.clone());
                        health.error = None;
                        built.capture.set_light(light_level);
                        frame_pipe = Some(built);
                    }
                    Err(e) => health.error = Some(format!("capture pipeline failed: {e}")),
                }
            }
            if stats_at.elapsed() >= Duration::from_secs(1) {
                stats_at = Instant::now();
                let plugin_block = &game_bridge.bridge().plugin;
                let frames = frame_pipe.as_ref().map_or(0, |p| p.capture.frames.load(Ordering::Relaxed));

                let screen_frame = camera::drawn_frame(
                    plugin_block.screen_frame.load(Ordering::Relaxed),
                    plugin_block.cab_frame.load(Ordering::Relaxed),
                );
                let screen_age = plugin_block.heartbeat.load(Ordering::Relaxed).saturating_sub(screen_frame);
                health.frames_per_second = frames.saturating_sub(frames_seen);
                health.dropped_total = frame_pipe.as_ref().map_or(0, |p| p.capture.dropped.load(Ordering::Relaxed));

                let alive = heartbeat_watch.update(plugin_block.heartbeat.load(Ordering::Relaxed), Instant::now());
                health.game_connected = plugin_block.pid.load(Ordering::Relaxed) != 0 && alive && game_bridge.matches();

                if !game_bridge.matches() && plugin_block.pid.load(Ordering::Relaxed) != 0 {
                    health.error = Some("the game's YestPlay plugin is another version: restart the game".into());
                }
                health.game = health
                    .game_connected
                    .then(|| yestplay_setup::game::Kind::of_bridge(plugin_block.game.load(Ordering::Relaxed)))
                    .flatten();
                health.screen_drawing = health.game_connected && screen_frame != 0 && screen_age < 120;
                health.truck_supported = match plugin_block.truck_supported.load(Ordering::Relaxed) {
                    _ if !health.game_connected => None,
                    yestplay_shared::TRUCK_SUPPORTED => Some(true),
                    yestplay_shared::TRUCK_UNSUPPORTED => Some(false),
                    _ => None,
                };
                health.coach_speakers = coach_speaker_sets
                    .as_ref()
                    .filter(|_| health.game_connected)
                    .map(|(_, passengers)| passengers.len() as u32);
                health.game_elevated = health.game_connected && runs_elevated;
                let mut profiles = vec![(performance::Profile::Cab, cab_view.environment())];
                if let Some(player_ref) = &sp_player {
                    profiles.push((performance::Profile::Spotify, player_ref.view().environment()));
                }
                if let Some(player_ref) = &am_player {
                    profiles.push((performance::Profile::AppleMusic, player_ref.view().environment()));
                }
                let sample = health.game_connected.then(|| performance::Sample {
                    game_frames: plugin_block.heartbeat.load(Ordering::Relaxed),
                    in_view: health.screen_drawing,
                    sent: frames,
                    captured: frame_pipe.as_ref().map_or(0, |p| p.capture.arrived.load(Ordering::Relaxed)),
                    waited: health.dropped_total,
                });
                cost_meter.second(Instant::now(), sample, &cab_view, &profiles);
                report_health(&mut host_cfg, &health);
                frames_seen = frames;
            }
        }

        // 自訂素材清單在背景執行緒列出，避免解碼圖片阻塞畫面。
        let customize_version = host_cfg.customize_changed.load(Ordering::Acquire);
        if custom_version_sent != Some(customize_version) {
            custom_version_sent = Some(customize_version);
            let (dir, list) = (custom_folder.clone(), custom_tx.clone());
            std::thread::spawn(move || {
                let _ = list.send(customize_list_message(&customize::list(&dir)));
            });
        }
        while let Ok(msg_text) = custom_rx.try_recv() {
            send_page(&cab_view, &msg_text);
            custom_cached = Some(msg_text);
        }

        // 設定有新版本才套用，避免每圈重複寫入共享狀態。
        if settings_applied_gen != Some(host_cfg.settings.generation()) {
            settings_applied_gen = Some(host_cfg.settings.generation());

            apply_settings(
                &mut host_cfg,
                &game_bridge,
                &cab_view,
                &mut gpu_list,
                &mut picked_gpu,
                &mut health,
                frame_pipe.as_ref(),
                &mut pointer_tracker,
            );
        }

        // 指標與按鍵先行，其後是路線、地圖與存檔更新。
        let plugin_block = &game_bridge.bridge().plugin;
        let covered = yestplay_shared::parking_camera_shown(
            plugin_block.parking_frame.load(Ordering::Acquire),
            plugin_block.heartbeat.load(Ordering::Acquire),
        );
        let mouse = pointer_tracker.update(&plugin_block.pointer, &cab_view, covered);
        cursor_art.follow(mouse, Instant::now());

        forward_keybinds(&game_bridge, &cab_view, &mut press_counts_seen, &mut hold_counts_seen);

        // 遊戲路線更新：先送路線本身，再送玩家停靠點。
        while let Ok(update) = route_monitor.updates.try_recv() {
            if let RouteUpdate::Paths { id, .. } = &update
                && route_id_seen != Some(*id)
            {
                continue;
            }
            let msg_text = route_message_for(&update);
            match update {
                RouteUpdate::Next(_) => next_cached = Some(msg_text.clone()),
                RouteUpdate::Paths { .. } => paths_cached = Some(msg_text.clone()),
                RouteUpdate::Offered { .. } => {}
                RouteUpdate::Route { id, nodes, waypoints } => {
                    route_id_seen = Some(id);
                    route_node_uids = Some(nodes.iter().map(|node| node.uid).collect());
                    route_via_uids = waypoints;
                    (route_cached, paths_cached, next_cached) = (Some(msg_text.clone()), None, None);
                }
                RouteUpdate::None => {
                    route_id_seen = None;
                    route_node_uids = None;
                    route_via_uids.clear();
                    (route_cached, paths_cached, next_cached) = (Some(msg_text.clone()), None, None);
                }
            }
            send_page(&cab_view, &msg_text);

            if route_cached.as_deref() == Some(msg_text.as_str()) {
                let hidden = handover_state.as_ref().map(|follow| follow.handover.handed()).unwrap_or_default();
                let stops = stops_message(
                    route_id_seen,
                    route_node_uids.as_deref(),
                    &route_via_uids,
                    &[hidden, &kept_vias].concat(),
                );
                send_page(&cab_view, &stops);
                stops_cached = Some(stops);
            }
        }

        // 地圖狀態變化才通知頁面與伴隨視窗。
        while let Ok(update) = map_monitor.updates.try_recv() {
            if map_displayed != (update.folder.clone(), update.built) {
                map_displayed = (update.folder.clone(), update.built);
                send_page(&cab_view, &maps::map_message(map_displayed.0.as_deref(), map_displayed.1));
                (health.map_folder, health.map_built) = map_displayed.clone();
                report_health(&mut host_cfg, &health);
            }
            if health.map != update.status || health.profile_maps != update.profiles {
                health.map = update.status;
                health.profile_maps = update.profiles;
                report_health(&mut host_cfg, &health);
            }
        }

        // 玩家存檔與零件喇叭更新。
        while let Ok(player_ref) = save_monitor.updates.try_recv() {
            save_messages = player_messages_for(&player_ref);
            for msg_text in &save_messages {
                send_page(&cab_view, msg_text);
            }
        }
        while let Ok(found) = save_monitor.speakers.try_recv() {
            fitted_speakers = Some(found);
        }

        // 駕駛室頁面訊息：逐一分派，處理次序即到達次序。
        for msg_text in cab_view.take_page_messages() {
            match parse_page_message(&msg_text) {
                Some(PageMessage::Ready) => {
                    // 頁面重新載入後，把目前狀態完整重送一次。

                    spectrum_on = false;
                    cursor_mode_told = None;
                    startup::mark("page: running (its scripts loaded)");
                    telemetry_seen = None;
                    truck_seen = None;
                    job_seen = None;
                    layout_seen = None;
                    typing_seen = None;
                    let route = route_cached
                        .iter()
                        .chain(&stops_cached)
                        .chain(&paths_cached)
                        .chain(&next_cached);
                    send_page(&cab_view, &game_shown_message(window_shown));
                    send_page(&cab_view, &game_message(process_running));
                    send_page(&cab_view, &truckersmp_message(under_tmp, tmp_game));
                    send_page(&cab_view, &maps::map_message(map_displayed.0.as_deref(), map_displayed.1));
                    if sp_player.is_some() {
                        send_page(&cab_view, &spotify::state_message(sp_state.as_ref(), sp_signing_in));
                        if let Some(playback) = &sp_playback_cached {
                            send_page(&cab_view, playback);
                        }
                    }
                    if am_player.is_some() {
                        let signing_now = am_window_open || am_confirming;
                        let msg_text = apple_music::state_message(am_state.as_ref(), signing_now);
                        send_page(&cab_view, &msg_text);
                        if let Some(playback) = &am_playback_cached {
                            send_page(&cab_view, playback);
                        }
                    }
                    if ytm_player.is_some() {
                        let signing_now = ytm_window_open || ytm_confirming;
                        let msg_text = youtube_music::state_message(ytm_state.as_ref(), signing_now);
                        send_page(&cab_view, &msg_text);
                        if let Some(playback) = &ytm_playback_cached {
                            send_page(&cab_view, playback);
                        }
                    }
                    send_page(&cab_view, &settings_message(&host_cfg.settings.get()));
                    if let Some(msg_text) = &custom_cached {
                        send_page(&cab_view, msg_text);
                    }
                    let yt_messages = yt_cached.iter().chain(&yt_account_cached);
                    let all = save_messages.iter().chain(route).chain(yt_messages);
                    for msg_text in all {
                        send_page(&cab_view, msg_text);
                    }
                }
                Some(PageMessage::Yestplay { open }) => {
                    if health.yestplay_open != Some(open) {
                        health.yestplay_open = Some(open);
                        report_health(&mut host_cfg, &health);
                    }
                }
                Some(PageMessage::Startup { stage }) => startup::mark(&format!("page: {stage}")),
                Some(PageMessage::Guidance { line }) => log!("route: the cab's guidance, {line}"),
                Some(PageMessage::TruckStrip { strip }) => {
                    let mut settings_value = host_cfg.settings.get();
                    if settings_value.screen.truck_strip != strip {
                        settings_value.screen.truck_strip = strip;
                        save_settings(&mut host_cfg, &settings_value);
                    }
                }
                Some(PageMessage::Spectrum { on }) => spectrum_on = on,
                Some(PageMessage::Brightness { level }) => {
                    light_level = brightness::light(level);
                    if let Some(frame_pipe) = &frame_pipe {
                        frame_pipe.capture.set_light(light_level);
                    }
                }

                Some(PageMessage::CursorLight { light }) => {
                    if !frame_pipe.as_ref().is_some_and(|frame_pipe| frame_pipe.capture.light_under().is_some()) {
                        cursor_art.set_light(light, Instant::now());
                    }
                }
                Some(PageMessage::CursorArea { area }) => cursor_art.set_area(Some(area)),
                Some(PageMessage::Equalizer { equalizer: curve, custom }) => {
                    let mut settings_value = host_cfg.settings.get();

                    let sound = settings::SoundSettings { equalizer: curve.clamped(), custom, ..settings_value.sound };
                    tone = sound.playing();
                    if settings_value.sound != sound {
                        settings_value.sound = sound;
                        save_settings(&mut host_cfg, &settings_value);
                    }
                }
                Some(PageMessage::Wallpaper { id }) => {
                    let mut settings_value = host_cfg.settings.get();
                    if settings_value.look.wallpaper.as_deref() != Some(id.as_str()) && id.len() <= 300 {
                        settings_value.look.wallpaper = Some(id);
                        save_settings(&mut host_cfg, &settings_value);
                    }
                }
                Some(PageMessage::Youtube { command }) => {
                    if command == youtube::Command::Close {
                        if let Some(closing) = yt_player.take() {
                            closing.close(&stage);
                        }
                        yt_cached = None;
                        send_page(&cab_view, &youtube::state_message(None));
                    } else if yt_player.is_none() && matches!(command, youtube::Command::Hide) {
                    } else if let Some(player_ref) = start_youtube(&mut yt_player, &stage, &host_cfg) {
                        let _ = player_ref.command(&command);

                        if command == youtube::Command::SignOut
                            && let Some(music) = &ytm_player
                        {
                            let _ = music.reload();
                        }
                    }
                }
                Some(PageMessage::Spotify { command }) => {
                    if sp_player.is_none() && matches!(command, spotify::Command::Pause) {
                    } else if let Some(player_ref) = start_spotify(&mut sp_player, &stage, &host_cfg) {
                        let _ = player_ref.command(&command);
                    }
                }
                Some(PageMessage::AppleMusic { command }) => {
                    if am_player.is_none() && matches!(command, apple_music::Command::Pause) {
                    } else if let Some(player_ref) = start_apple_music(&mut am_player, &stage, &host_cfg) {
                        let _ = player_ref.command(&command);
                    }
                }
                Some(PageMessage::YoutubeMusic { command }) => {
                    if ytm_player.is_none() && matches!(command, youtube_music::Command::Pause) {
                    } else if let Some(player_ref) = start_youtube_music(&mut ytm_player, &stage, &host_cfg) {
                        let _ = player_ref.command(&command);

                        if command == youtube_music::Command::SignOut
                            && let Some(player_ref) = &yt_player
                        {
                            let _ = player_ref.reload();
                        }
                    }
                }
                Some(PageMessage::Typing { selection }) => {
                    game_bridge.bridge().typing.selection.store(selection, Ordering::Release);
                }
                Some(PageMessage::TypingEnglish { english }) => {
                    game_bridge
                        .bridge()
                        .typing
                        .english
                        .store(u32::from(english), Ordering::Release);
                }
                Some(PageMessage::Routes { id, node, also }) => {
                    let to = u64::from_str_radix(&node, 16).unwrap_or(0);
                    let also = also.as_deref().and_then(|node| u64::from_str_radix(node, 16).ok());
                    match (&map_displayed.0, &telemetry_seen) {
                        (Some(folder), Some(t)) => {
                            route_planner.ask(id, &maps_folder, folder, (t.x as f32, t.z as f32, t.heading), to, also)
                        }
                        _ => {
                            send_page(&cab_view, 
                                &serde_json::json!({ "type": "routes", "id": id, "routes": [] }).to_string(),
                            );
                        }
                    }
                }
                Some(PageMessage::Route { id, action, node }) => {
                    let node = node.as_deref().and_then(|node| u64::from_str_radix(node, 16).ok()).unwrap_or(0);
                    let block = &game_bridge.bridge().route;
                    handover_state = None;
                    if let Some(overtaken) = route_requests.ask(block, id, action.into(), node, &[], Instant::now()) {
                        send_page(&cab_view, &overtaken);
                    }
                }
                Some(PageMessage::Detours { id, nodes }) => {
                    let end = route_node_uids.as_ref().and_then(|uids| uids.iter().rev().find(|&&uid| uid != 0).copied());
                    let stops = nodes.iter().map(|node| u64::from_str_radix(node, 16).unwrap_or(0)).collect();
                    if let (Some(folder), Some(t), Some(end)) = (&map_displayed.0, &telemetry_seen, end) {
                        route_planner.ask_detours(id, &maps_folder, folder, (t.x as f32, t.z as f32, t.heading), end, stops);
                    }
                }
                Some(PageMessage::Follow { id, index }) => {
                    let picked = route_planner.last.as_ref().filter(|last| last.id == id).and_then(|last| {
                        Some((
                            last.routes.get(index)?.clone(),
                            last.roads.get(index)?.clone(),
                            last.positions.get(index)?.clone(),
                        ))
                    });
                    match picked {
                        Some((picked, roads, positions)) if picked.len() > 1 => {
                            let end = picked[picked.len() - 1];
                            let block = &game_bridge.bridge().route;
                            let _ = route_requests.ask(
                                block,
                                id | FOLLOWING,
                                yestplay_shared::RouteAction::Follow,
                                end,
                                &[],
                                Instant::now(),
                            );
                            let handover = handover::Handover::new(picked, roads, &positions);

                            kept_vias.clear();
                            handover_state = Some(Following { id, handover, positions, answered: None });
                        }
                        _ => {
                            send_page(&cab_view, &followed_message(id, false, "unexpected"));
                        }
                    }
                }
                None => {}
            }
        }
        // 路線規劃、改道與交接的回覆。
        if let Some(routes) = route_planner.answer() {
            send_page(&cab_view, &routes);
            if let Some(last) = &route_planner.last {
                route_monitor.offer(last.id, &last.routes, &last.positions);
            }
        }
        if let Some(detours) = route_planner.detours() {
            send_page(&cab_view, &detours);
        }
        if let Some(answer_text) = route_requests.answer(&game_bridge.bridge().route, Instant::now()) {
            let reply: serde_json::Value = serde_json::from_str(&answer_text).unwrap_or_default();
            let id = reply["id"].as_u64().unwrap_or(0) as u32;
            if id & FOLLOWING == 0 {
                send_page(&cab_view, &answer_text);
            } else if let Some(follow) = handover_state.as_mut().filter(|follow| follow.id == id & !FOLLOWING) {
                match reply["answer"].as_str() {
                    Some("done") => follow.answered = Some((Instant::now(), route_id_seen)),
                    other => {
                        send_page(&cab_view, &followed_message(follow.id, false, other.unwrap_or("noAnswer")));
                        handover_state = None;
                    }
                }
            }
        }

        // 交接路線後，等待遊戲新路線並逐次核對是否跟隨。
        if let Some(follow) = handover_state.as_mut()
            && let Some((since, before)) = follow.answered
        {
            if route_id_seen != before
                && let Some(game) = &route_node_uids
            {
                let step = follow.handover.read(game);
                let picked = follow.handover.picked();
                let end = picked[picked.len() - 1];
                let block = &game_bridge.bridge().route;
                match step {
                    handover::Step::Follows => {
                        log!("route handed over: the game follows it ({} waypoints)", follow.handover.handed().len());
                        send_page(&cab_view, &followed_message(follow.id, true, "done"));

                        kept_vias = follow.handover.handed().to_vec();
                        let stops = stops_message(route_id_seen, route_node_uids.as_deref(), &route_via_uids, &kept_vias);
                        send_page(&cab_view, &stops);
                        stops_cached = Some(stops);
                        handover_state = None;
                    }
                    handover::Step::GivesUp => {
                        log!("route handed over: the game takes its own way");
                        kept_vias.clear();

                        if !follow.handover.handed().is_empty() {
                            let _ = route_requests.ask(
                                block,
                                follow.id | FOLLOWING,
                                yestplay_shared::RouteAction::Follow,
                                end,
                                &[],
                                Instant::now(),
                            );
                        }
                        send_page(&cab_view, &followed_message(follow.id, false, "ownWay"));
                        handover_state = None;
                    }
                    step => {
                        match step {
                            handover::Step::Hold { parts, via } => {
                                let at = |index: usize| follow.positions.get(index).copied().unwrap_or_default();
                                let (left, held) = (at(parts), at(via));
                                log!(
                                    "route handed over: the game leaves the route picked at node {:x} ({:.0}, {:.0}); waypoint at node {:x} ({:.0}, {:.0}), {} in all",
                                    picked[parts],
                                    left[0],
                                    left[1],
                                    picked[via],
                                    held[0],
                                    held[1],
                                    follow.handover.handed().len()
                                );
                            }
                            handover::Step::TryWithout(via) => {
                                log!(
                                    "route handed over: the game follows it; trying without the waypoint at node {via:x}"
                                );
                            }
                            handover::Step::PutBack => {
                                log!(
                                    "route handed over: that waypoint is needed; the ones that held the game handed back"
                                )
                            }
                            handover::Step::Follows | handover::Step::GivesUp => {}
                        }
                        let vias = follow.handover.handed();
                        let _ = route_requests.ask(
                            block,
                            follow.id | FOLLOWING,
                            yestplay_shared::RouteAction::Follow,
                            end,
                            vias,
                            Instant::now(),
                        );
                        follow.answered = None;
                    }
                }
            } else if since.elapsed() >= Duration::from_secs(6) {
                let answer_text = if runs_elevated { "elevated" } else { "noAnswer" };
                send_page(&cab_view, &followed_message(follow.id, false, answer_text));
                handover_state = None;
            }
        }

        // 四個網頁播放器的回報依序轉發給頁面；遊戲關閉時一併關閉。
        if let Some(player_ref) = &yt_player {
            if player_ref.failed() || close_players {
                log_player_closed(
                    "[youtube] closed with the game",
                    "[youtube] its browser failed: closed, the page opens it again",
                    close_players,
                    &mut yt_log,
                );
                if let Some(failed) = yt_player.take() {
                    failed.close(&stage);
                }
                yt_cached = None;
                send_page(&cab_view, &youtube::state_message(None));
            } else {
                let mut state_now = None;
                for incoming_report in player_ref.take_reports() {
                    match incoming_report {
                        youtube::Report::Spectrum(bars) => {
                            send_page(&cab_view, &speakers::spectrum_message(&bars));
                        }
                        youtube::Report::Answer(answer_text) => {
                            send_page(&cab_view, &youtube::answer_message(&answer_text));
                        }
                        youtube::Report::Account(account) => {
                            let msg_text = youtube::account_message(&account);
                            send_page(&cab_view, &msg_text);
                            yt_account_cached = Some(msg_text);
                            if health.youtube_signed_in != Some(account.signed_in) {
                                health.youtube_signed_in = Some(account.signed_in);
                                report_health(&mut host_cfg, &health);
                            }
                        }
                        youtube::Report::SignInWindow(open) => {
                            send_page(&cab_view, &youtube::sign_in_message(open));
                            yt_window_open = open;
                            health.youtube_signing_in = yt_window_open || yt_confirming;
                            report_health(&mut host_cfg, &health);
                        }
                        youtube::Report::Confirming(confirming) => {
                            if confirming && let Some(music) = &ytm_player {
                                let _ = music.reload();
                            }
                            yt_confirming = confirming;
                            health.youtube_signing_in = yt_window_open || yt_confirming;
                            report_health(&mut host_cfg, &health);
                        }
                        youtube::Report::State(latest) => {
                            let heard_now = youtube_heard(&latest);
                            let loading = heard_now.doing == play_log::Doing::Loading;
                            if let Some(line) = yt_log.heard(Some(heard_now)) {
                                log!("{line}");
                            }

                            if yt_stuck.heard(latest.video.as_deref(), loading, Instant::now()) {
                                let video = latest.video.as_deref().unwrap_or("?");
                                let why =
                                    latest.diag.as_ref().map_or("nothing read".to_owned(), |diag| diag.to_string());
                                log!(
                                    "[youtube] {video} still loading after {} s: {why}",
                                    play_log::STUCK_AFTER.as_secs()
                                );
                            }
                            if yt_was_playing && latest.state == 3 {
                                let video = latest.video.as_deref().unwrap_or("?");
                                log!("[youtube] {video} stopped to buffer at {:.1} s", latest.time);
                            }
                            yt_was_playing = latest.state == 1;

                            if let Some(picture) = &latest.picture {
                                let seen = (latest.video.clone(), picture.clone());
                                if yt_picture_seen.as_ref() != Some(&seen) {
                                    let video = latest.video.as_deref().unwrap_or("?");
                                    log!("[youtube] {video}'s picture isn't over the whole page: {picture}");
                                    yt_picture_seen = Some(seen);
                                }
                            }
                            state_now = Some(latest);
                        }
                    }
                }
                if let Some(state_now) = state_now {
                    let msg_text = youtube::state_message(Some(&state_now));
                    send_page(&cab_view, &msg_text);
                    yt_cached = Some(msg_text);
                }
            }
        }

        if let Some(player_ref) = &sp_player {
            if player_ref.failed() || close_players {
                log_player_closed(
                    "[spotify] closed with the game",
                    "[spotify] its browser failed: closed, the page opens it again",
                    close_players,
                    &mut sp_log,
                );
                if let Some(failed) = sp_player.take() {
                    failed.close(&stage);
                }
                sp_state = None;
                sp_playback_cached = None;
                health.spotify_signed_in = None;
                health.spotify_signing_in = false;
                sp_confirming = false;
                report_health(&mut host_cfg, &health);
                send_page(&cab_view, &spotify::state_message(None, false));
                send_page(&cab_view, &spotify::playback_message(None));
            } else {
                let mut state_dirty = false;
                for incoming_report in player_ref.take_reports() {
                    match incoming_report {
                        spotify::Report::Spectrum(bars) => {
                            send_page(&cab_view, &speakers::spectrum_message(&bars));
                        }
                        spotify::Report::State(state_now) => {
                            if health.spotify_signed_in != Some(state_now.signed_in) {
                                health.spotify_signed_in = Some(state_now.signed_in);
                                report_health(&mut host_cfg, &health);
                            }
                            sp_state = Some(state_now);
                            state_dirty = true;
                        }
                        spotify::Report::SignInWindow(open) => {
                            sp_signing_in = open;
                            health.spotify_signing_in = sp_signing_in || sp_confirming;
                            report_health(&mut host_cfg, &health);
                            state_dirty = true;
                        }
                        spotify::Report::Confirming(confirming) => {
                            sp_confirming = confirming;
                            health.spotify_signing_in = sp_signing_in || sp_confirming;
                            report_health(&mut host_cfg, &health);
                        }

                        spotify::Report::Answer(answer_text) => {
                            send_page(&cab_view, &spotify::answer_message(&answer_text));
                        }
                        spotify::Report::Timing(timing) => log!("{}", timing.line()),
                        spotify::Report::Playback(playback) => {
                            let here = playback.as_deref().filter(|playback| playback.here != Some(false));
                            let heard_now = here.map(|playback| play_log::Heard {
                                doing: if playback.playing {
                                    play_log::Doing::Playing
                                } else {
                                    play_log::Doing::Paused
                                },
                                track: playback.track.as_ref().map(|track| track.uri.as_str()),
                                position: playback.position,
                            });
                            if let Some(line) = sp_log.heard(heard_now) {
                                log!("{line}");
                            }
                            let msg_text = spotify::playback_message(playback.as_deref());
                            send_page(&cab_view, &msg_text);
                            sp_playback_cached = Some(msg_text);
                        }
                    }
                }
                if state_dirty {
                    send_page(&cab_view, &spotify::state_message(sp_state.as_ref(), sp_signing_in));
                }
            }
        }

        if let Some(player_ref) = &am_player {
            if player_ref.failed() || close_players {
                log_player_closed(
                    "[apple music] closed with the game",
                    "[apple music] its browser failed: closed, the page opens it again",
                    close_players,
                    &mut am_log,
                );
                if let Some(failed) = am_player.take() {
                    failed.close(&stage);
                }
                am_state = None;
                am_playback_cached = None;
                (am_window_open, am_confirming) = (false, false);
                health.apple_music_signed_in = None;
                health.apple_music_signing_in = false;
                report_health(&mut host_cfg, &health);
                send_page(&cab_view, &apple_music::state_message(None, false));
                send_page(&cab_view, &apple_music::playback_message(None));
            } else {
                let mut state_dirty = false;
                for incoming_report in player_ref.take_reports() {
                    match incoming_report {
                        apple_music::Report::Spectrum(bars) => {
                            send_page(&cab_view, &speakers::spectrum_message(&bars));
                        }
                        apple_music::Report::State(state_now) => {
                            if health.apple_music_signed_in != Some(state_now.signed_in) {
                                health.apple_music_signed_in = Some(state_now.signed_in);
                                report_health(&mut host_cfg, &health);
                            }
                            am_state = Some(state_now);
                            state_dirty = true;
                        }
                        apple_music::Report::SignInWindow(open) => {
                            am_window_open = open;
                            state_dirty = true;
                        }

                        apple_music::Report::Confirming(confirming) => {
                            am_confirming = confirming;
                            state_dirty = true;
                        }

                        apple_music::Report::Answer(answer_text) => {
                            send_page(&cab_view, &apple_music::answer_message(&answer_text));
                        }

                        apple_music::Report::Timing(timing) => log!("{}", timing.line()),
                        apple_music::Report::Playback(playback) => {
                            let heard_now = playback.as_deref().map(|playback| play_log::Heard {
                                doing: play_log::doing(playback.loading, playback.playing),
                                track: playback.track.as_ref().map(|track| track.id.as_str()),
                                position: playback.position,
                            });
                            if let Some(line) = am_log.heard(heard_now) {
                                log!("{line}");
                            }
                            let msg_text = apple_music::playback_message(playback.as_deref());
                            send_page(&cab_view, &msg_text);
                            am_playback_cached = Some(msg_text);
                        }
                    }
                }
                if state_dirty {
                    let signing_now = am_window_open || am_confirming;
                    if health.apple_music_signing_in != signing_now {
                        health.apple_music_signing_in = signing_now;
                        report_health(&mut host_cfg, &health);
                    }
                    let msg_text = apple_music::state_message(am_state.as_ref(), signing_now);
                    send_page(&cab_view, &msg_text);
                }
            }
        }

        if let Some(player_ref) = &ytm_player {
            if player_ref.failed() || close_players {
                log_player_closed(
                    "[youtube music] closed with the game",
                    "[youtube music] its browser failed: closed, the page opens it again",
                    close_players,
                    &mut ytm_log,
                );
                if let Some(failed) = ytm_player.take() {
                    failed.close(&stage);
                }
                ytm_state = None;
                ytm_playback_cached = None;
                (ytm_window_open, ytm_confirming) = (false, false);
                send_page(&cab_view, &youtube_music::state_message(None, false));
                send_page(&cab_view, &youtube_music::playback_message(None));
            } else {
                let mut state_dirty = false;
                for incoming_report in player_ref.take_reports() {
                    match incoming_report {
                        youtube_music::Report::Spectrum(bars) => {
                            send_page(&cab_view, &speakers::spectrum_message(&bars));
                        }
                        youtube_music::Report::State(state_now) => {
                            if health.youtube_signed_in != Some(state_now.signed_in) {
                                health.youtube_signed_in = Some(state_now.signed_in);
                                report_health(&mut host_cfg, &health);
                            }
                            ytm_state = Some(state_now);
                            state_dirty = true;
                        }
                        youtube_music::Report::SignInWindow(open) => {
                            ytm_window_open = open;
                            state_dirty = true;
                        }

                        youtube_music::Report::Confirming(confirming) => {
                            if confirming && let Some(yt_player) = &yt_player {
                                let _ = yt_player.reload();
                            }
                            ytm_confirming = confirming;
                            state_dirty = true;
                        }

                        youtube_music::Report::Answer(answer_text) => {
                            send_page(&cab_view, &youtube_music::answer_message(&answer_text));
                        }

                        youtube_music::Report::Timing(timing) => log!("{}", timing.line()),
                        youtube_music::Report::Playback(playback) => {
                            let heard_now = playback.as_deref().map(|playback| play_log::Heard {
                                doing: play_log::doing(playback.loading, playback.playing),
                                track: Some(playback.track.video.as_str()),
                                position: playback.position,
                            });
                            if let Some(line) = ytm_log.heard(heard_now) {
                                log!("{line}");
                            }
                            let msg_text = youtube_music::playback_message(playback.as_deref());
                            send_page(&cab_view, &msg_text);
                            ytm_playback_cached = Some(msg_text);
                        }
                    }
                }
                if state_dirty {
                    let signing_now = ytm_window_open || ytm_confirming;
                    let msg_text = youtube_music::state_message(ytm_state.as_ref(), signing_now);
                    send_page(&cab_view, &msg_text);
                }
            }
        }

        // 玩家實體鍵盤輸入與打字狀態。
        forward_typing(&game_bridge, &cab_view, &mut typing_seen);

        // 依相機位置與頭部方向，更新各播放器的駕駛室音場。
        if let (Some(truck), Some(telemetry)) = (&truck_seen, &telemetry_seen) {
            let plugin_block = &game_bridge.bridge().plugin;

            let cab_drawn = camera::drawn_frame(
                plugin_block.screen_frame.load(Ordering::Acquire),
                plugin_block.cab_frame.load(Ordering::Acquire),
            );
            let game_frame = plugin_block.heartbeat.load(Ordering::Acquire);
            let (electrics, paused) = (telemetry.electric_enabled, telemetry.paused);
            let outside = camera_tracker.outside(truck.id.as_str(), cab_drawn, game_frame, electrics, paused);
            if outside != outside_before {
                outside_before = outside;
                log!("camera: {} the cab", if outside { "outside" } else { "in" });
            }

            let gone = menu_tracker.update(paused, camera::drawn(cab_drawn, game_frame), outside);
            if gone != menu_vanished {
                menu_vanished = gone;
                if gone {
                    log!("the game's menu has gone, the game about to run again");
                }
                send_page(&cab_view, &serde_json::json!({ "type": "menuGone", "gone": gone }).to_string());
            }
            let distance = camera::Camera::distance(telemetry, outside).unwrap_or(0.0) as f32;
            let turn = game_prefs.camera().steering_turn(telemetry.steering);
            let head = speakers::Head::of(telemetry).turned(turn);

            let truck_speakers = match (&coach_speaker_sets, &fitted_speakers) {
                (Some((driver, passengers)), _) => Some(match host_cfg.settings.get().sound.coach {
                    settings::CoachSpeakers::Driver => driver.as_slice(),
                    settings::CoachSpeakers::Passengers => passengers.as_slice(),
                }),
                (None, Some(found)) if found.truck == *truck => found.speakers.as_deref(),
                _ if speakers::by_parts(truck.id.as_str()) => None,
                _ => speakers::in_truck(truck.id.as_str()),
            };
            if let Some(player_ref) = &yt_player {
                let _ = player_ref.cab(truck_speakers, head, outside, distance, tone, spectrum_on);
            }
            if let Some(player_ref) = &am_player {
                let _ = player_ref.cab(truck_speakers, head, outside, distance, tone, spectrum_on);
            }
            if let Some(player_ref) = &ytm_player {
                let _ = player_ref.cab(truck_speakers, head, outside, distance, tone, spectrum_on);
            }
            if let Some(player_ref) = &sp_player {
                let _ = player_ref.cab(truck_speakers, head, outside, distance, tone, spectrum_on);
            }
        }

        // TruckersMP 周邊玩家，限速轉發。
        forward_nearby(&game_bridge, &cab_view, under_tmp, &mut nearby_frame_sent, &mut nearby_sent_at);

        // 遙測、貨車、貨單與螢幕版面，每 50 毫秒檢查一次。
        if telemetry_sent_at.elapsed() >= Duration::from_millis(50) {
            telemetry_sent_at = Instant::now();
            let plugin_block = &game_bridge.bridge().plugin;

            if process_running
                && let Some(telemetry) = plugin_block.telemetry.read()
                && telemetry_seen != Some(telemetry)
            {
                telemetry_seen = Some(telemetry);
                let msg_text = serde_json::json!({ "type": "telemetry", "data": telemetry });
                send_page(&cab_view, &msg_text.to_string());
            }
            if let Some(truck) = plugin_block.truck.read()
                && truck_seen != Some(truck)
            {
                if truck != TruckInfo::default() {
                    startup::mark("host: truck sent to the page");
                }
                truck_seen = Some(truck);

                if let Some(layout_id) = layout_seen {
                    place_page(layout_id, truck_seen.as_ref(), &mut page_box, &stage, &cab_view, &mut pointer_tracker);
                }
                coach_speaker_sets = speakers::coach(truck.id.as_str(), truck.axles).map(|coach| {
                    let sets = (coach.driver_speakers(truck.head), coach.passenger_speakers(truck.head));
                    log!(
                        "speakers: {} ({}), {} axles: coach {}, the driver's {}, the passengers' {}",
                        truck.id.as_str(),
                        truck.plate.as_str(),
                        truck.axles,
                        coach.interior,
                        sets.0.len(),
                        sets.1.len()
                    );
                    sets
                });
                if coach_speaker_sets.is_none() && speakers::is_coach(truck.id.as_str()) {
                    let (id, plate) = (truck.id.as_str(), truck.plate.as_str());
                    log!("speakers: {id} ({plate}): no coach body on {} axles", truck.axles);
                }
                save_monitor.truck(truck);
                let msg_text = serde_json::json!({ "type": "truck", "data": truck });
                send_page(&cab_view, &msg_text.to_string());
            }
            if let Some(job) = plugin_block.job.read()
                && job_seen != Some(job)
            {
                job_seen = Some(job);
                let msg_text = serde_json::json!({ "type": "job", "data": job });
                send_page(&cab_view, &msg_text.to_string());
            }
            let layout_id = plugin_block.screen_layout.load(Ordering::Acquire);
            if layout_seen != Some(layout_id) {
                layout_seen = Some(layout_id);

                place_page(layout_id, truck_seen.as_ref(), &mut page_box, &stage, &cab_view, &mut pointer_tracker);
                send_page(&cab_view, &screen_message(layout_id));
            }
        }

        // 讓出 1 毫秒，避免忙碌迴圈佔滿 CPU。
        std::thread::sleep(Duration::from_millis(1));
    }
    // 結束時先撤下畫面代號與螢幕啟用旗標，再釋放擷取管線。

    host_block.frame_generation.store(0, Ordering::Release);
    host_block.screen_enabled.store(0, Ordering::Release);
    host_block.pid.store(0, Ordering::Release);
    drop(frame_pipe);
    if browser_exited {
        return Err(Box::new(BrowserGone));
    }
    if gpu_switched {
        return Err(Box::new(graphics::GpuChanged));
    }
    Ok(())
}

// ---- 錯誤與存活判定 ----

/// 駕駛室瀏覽器程序已結束，頁面隨之消失；須在新執行緒重新運行主機。
#[derive(Debug)]
pub struct BrowserGone;

impl std::fmt::Display for BrowserGone {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the cabin browser (WebView2) stopped")
    }
}

impl std::error::Error for BrowserGone {}

#[derive(Default)]
struct Liveness {
    last: Option<(u64, Instant)>,
}

const GAME_TIMEOUT: Duration = Duration::from_secs(3);

impl Liveness {
    fn update(&mut self, beat: u64, at: Instant) -> bool {
        match self.last {
            Some((seen, _)) if seen == beat => {}
            Some(_) => self.last = Some((beat, at)),
            None => self.last = Some((beat, at.checked_sub(GAME_TIMEOUT).unwrap_or(at))),
        }
        match self.last {
            Some((_, moved)) => at.duration_since(moved) < GAME_TIMEOUT,
            None => false,
        }
    }
}

// ---- 單一實例 ----

/// 同一 Windows 工作階段只容許一個主機實例，持有至程式結束。
pub struct Instance(windows::Win32::Foundation::HANDLE);

// 安全：具名互斥鎖的 HANDLE 只會在釋放時關閉一次，可跨執行緒移動。
unsafe impl Send for Instance {}

impl Instance {
    pub fn claim() -> Option<Self> {
        Self::claim_named(windows::core::w!(r"Local\YestPlay.Instance"))
    }

    fn claim_named(mutex_name: windows::core::PCWSTR) -> Option<Self> {
        use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
        // 安全：名稱為靜態字串，互斥鎖屬本程序所有。
        let mutex_handle =
            unsafe { windows::Win32::System::Threading::CreateMutexW(None, false, mutex_name) }.ok()?;
        // 安全：緊接建立呼叫後讀取本執行緒的錯誤碼。
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // 安全：此 HANDLE 剛開啟且無其他持有者，立即關閉。
            unsafe {
                let _ = CloseHandle(mutex_handle);
            }
            return None;
        }
        Some(Self(mutex_handle))
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // 安全：互斥鎖為本實例獨有，只在此關閉一次。

        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// 以訊息框告知玩家車機已經在運行。
pub fn tell_already_running() {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
    // 安全：靜態字串的訊息框，無擁有者視窗。

    unsafe {
        MessageBoxW(
            None,
            windows::core::w!("YestPlay is already running. Find it in the taskbar or the notification area."),
            windows::core::w!("YestPlay"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

/// 以訊息框通知玩家官網已有新版本，詢問是否前往下載；回傳玩家是否選「是」。
pub fn ask_update(version: &str, notes: Option<&str>) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONINFORMATION, MB_YESNO, MessageBoxW};
    let mut text = format!(
        "YestPlay 有新版本 {version}。\n是否前往官網下載更新？\n\nA new version of YestPlay ({version}) is available.\nOpen the download page now?"
    );
    if let Some(notes) = notes {
        text.push_str("\n\n");
        text.push_str(notes);
    }
    let text = windows::core::HSTRING::from(text.as_str());
    // 安全：訊息文字為存活至呼叫結束的寬字串，無擁有者視窗。
    unsafe { MessageBoxW(None, &text, windows::core::w!("YestPlay"), MB_YESNO | MB_ICONINFORMATION) == IDYES }
}

// ---- 遊戲程序探測 ----

/// 指定視窗是否為目前最前方的視窗。
pub fn in_front(handle_value: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // 安全：不傳入任何指標的單純查詢。
    let foreground = unsafe { GetForegroundWindow() };
    foreground.0 as isize == handle_value
}

fn is_shown(pid: u32) -> bool {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible};
    use windows::core::BOOL;

    struct Looking {
        game: u32,
        shown: bool,
    }
    unsafe extern "system" fn each(window: HWND, state_ptr: LPARAM) -> BOOL {
        // 安全：state_ptr 指向 EnumWindows 期間存活的 Looking，只讀取視窗資訊。
        unsafe {
            let probe = &mut *(state_ptr.0 as *mut Looking);
            let mut owner_pid = 0;
            GetWindowThreadProcessId(window, Some(&mut owner_pid));
            if owner_pid != probe.game || !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
                return BOOL(1);
            }
            let mut cloak_state = 0u32;
            let query = DwmGetWindowAttribute(
                window,
                DWMWA_CLOAKED,
                (&raw mut cloak_state).cast(),
                size_of::<u32>() as u32,
            );
            probe.shown = query.is_err() || cloak_state == 0;
            match probe.shown {
                true => BOOL(0),
                false => BOOL(1),
            }
        }
    }
    if pid == 0 {
        return true;
    }
    let mut probe = Looking { game: pid, shown: false };
    // 安全：回呼只寫入仍存活的 probe；提早停止時回傳錯誤屬預期。
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut probe as isize)) };
    probe.shown
}

fn is_elevated(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
    use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 {
        return false;
    }
    // 安全：HANDLE 均在此開啟並各關閉一次；輸出結構為本地變數並已給大小。
    unsafe {
        let Ok(process_handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut token_handle = HANDLE::default();
        let token_result = OpenProcessToken(process_handle, TOKEN_QUERY, &mut token_handle);
        let _ = CloseHandle(process_handle);
        if let Err(open_error) = token_result {
            return open_error.code() == E_ACCESSDENIED;
        }
        let mut elevation_info = TOKEN_ELEVATION::default();
        let mut returned_len = 0;
        let query = GetTokenInformation(
            token_handle,
            TokenElevation,
            Some((&raw mut elevation_info).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned_len,
        );
        let _ = CloseHandle(token_handle);
        query.is_ok() && elevation_info.TokenIsElevated != 0
    }
}

fn is_running(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    if pid == 0 {
        return false;
    }
    // 安全：HANDLE 在此開啟、以零等待查詢後關閉。
    unsafe {
        let Ok(process_handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            return false;
        };
        let still_running = WaitForSingleObject(process_handle, 0) == WAIT_TIMEOUT;
        let _ = CloseHandle(process_handle);
        still_running
    }
}

const TRUCKERSMP_MODULES: &[&str] = &["core_ets2mp.dll", "core_atsmp.dll"];

const TRUCKERSMP_CHECK_EVERY: Duration = Duration::from_secs(5);

fn has_module(process_id: u32, module_names: &[&str]) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    };
    if process_id == 0 {
        return false;
    }
    // 安全：快照 HANDLE 用後關閉一次；項目結構已設定大小。
    unsafe {
        let Ok(snapshot_handle) = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, process_id) else {
            return false;
        };
        let mut module_entry =
            MODULEENTRY32W { dwSize: size_of::<MODULEENTRY32W>() as u32, ..Default::default() };
        let mut matched = false;
        let mut has_entry = Module32FirstW(snapshot_handle, &mut module_entry).is_ok();
        while has_entry && !matched {
            let name_len =
                module_entry.szModule.iter().position(|&c| c == 0).unwrap_or(module_entry.szModule.len());
            let module_name = String::from_utf16_lossy(&module_entry.szModule[..name_len]);
            matched = module_names.iter().any(|wanted| module_name.eq_ignore_ascii_case(wanted));
            has_entry = Module32NextW(snapshot_handle, &mut module_entry).is_ok();
        }
        let _ = CloseHandle(snapshot_handle);
        matched
    }
}

// ---- 畫面管線與駕駛室瀏覽器 ----

fn pump_messages() {
    // 安全：只處理本執行緒訊息，msg 為本地變數。
    unsafe {
        let mut msg = MSG::default();
        loop {
            match PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                false => break,
                true => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

fn same_luid(left: LUID, right: LUID) -> bool {
    (left.LowPart, left.HighPart) == (right.LowPart, right.HighPart)
}

fn game_adapter(game_bridge: &BridgeMapping) -> Option<LUID> {
    let plugin_block = &game_bridge.bridge().plugin;
    match plugin_block.pid.load(Ordering::Acquire) {
        0 => None,
        _ => {
            let luid = LUID {
                LowPart: plugin_block.adapter_luid_low.load(Ordering::Relaxed),
                HighPart: plugin_block.adapter_luid_high.load(Ordering::Relaxed),
            };
            match (luid.LowPart, luid.HighPart) {
                (0, 0) => None,
                _ => Some(luid),
            }
        }
    }
}

fn build_pipeline(
    host_cfg: &Config,
    stage: &Stage,
    game_bridge: &Arc<BridgeMapping>,
    adapter_luid: Option<LUID>,
    frame_generation: u32,
) -> Result<Pipeline, Error> {
    let gpu_device = Gpu::new(adapter_luid)?;
    let shared_frame = Arc::new(SharedFrame::new(&gpu_device, host_cfg.width, host_cfg.height, frame_generation)?);
    let capture_pipe = Capture::start(&gpu_device, &stage.visual()?, shared_frame, game_bridge.clone())?;
    capture_pipe.set_frame_rate(host_cfg.settings.get().screen.frame_rate.fps());
    Ok(Pipeline { gpu: gpu_device, capture: capture_pipe })
}

fn place_page(
    layout_id: u32,
    truck: Option<&TruckInfo>,
    current_box: &mut yestplay_shared::PagePlace,
    stage: &Stage,
    cab_view: &OffscreenWebView,
    pointer_tracker: &mut Pointer,
) {
    let Some(index) = (layout_id as usize).checked_sub(1) else {
        return;
    };
    let truck_id = match truck {
        Some(info) => info.id.as_str(),
        None => "",
    };
    let place = yestplay_shared::page_place(index, truck_id);
    if place == *current_box {
        return;
    }
    *current_box = place;
    let yestplay_shared::PagePlace { left, top, width, rows, height } = place;
    log!("the page laid out {width}x{height}, shown in the frame's {width}x{rows} from ({left}, {top})");
    let _ = stage.set_page_place(place);
    let _ = cab_view.place(0.0, 0.0, width, height);
    pointer_tracker.set_size(width, height);
}

const CAB_TRIES: u32 = 3;

const CAB_RETRY_AFTER: Duration = Duration::from_secs(2);

const CAB_TRIES_AFTER_INVALID_STATE: u32 = 5;

const CAB_INVALID_STATE_WAIT: Duration = Duration::from_secs(3);

fn cab_webview(
    stage: &Stage,
    width: u32,
    height: u32,
    profile_dir: &std::path::Path,
) -> Result<OffscreenWebView, Error> {
    let mut tried = 1;
    loop {
        let error = match OffscreenWebView::new(stage, width, height, profile_dir) {
            Ok(view) => return Ok(view),
            Err(error) => error,
        };
        let invalid = webview::invalid_state(&error);
        let limit = match invalid {
            true => CAB_TRIES_AFTER_INVALID_STATE,
            false => CAB_TRIES,
        };
        if tried >= limit {
            log!("the cab's browser (WebView2) didn't start (try {tried} of {limit}): {error}");
            return Err(error);
        }
        match invalid {
            true => {
                log!(
                    "the cab's browser (WebView2) didn't start (try {tried} of {CAB_TRIES_AFTER_INVALID_STATE}): \
                     {error}; another browser of its profile is still running: waiting for it to go"
                );
                std::thread::sleep(CAB_INVALID_STATE_WAIT);
            }
            false => {
                log!(
                    "the cab's browser (WebView2) didn't start (try {tried} of {CAB_TRIES}): {error}; starting it again"
                );
                std::thread::sleep(CAB_RETRY_AFTER);
            }
        }
        tried += 1;
    }
}

// ---- 網頁播放器啟動 ----

fn ensure_player<'a, T, E: std::fmt::Display>(
    slot: &'a mut Option<T>,
    opened_line: &str,
    failed_label: &str,
    start: impl FnOnce() -> Result<T, E>,
) -> Option<&'a T> {
    if slot.is_none() {
        match start() {
            Ok(started) => {
                log!("{opened_line}");
                *slot = Some(started);
            }
            Err(error) => startup::mark(&format!("host: {failed_label} couldn't start: {error}")),
        }
    }
    slot.as_ref()
}

fn start_youtube<'a>(
    yt_player: &'a mut Option<youtube::YouTube>,
    stage: &Stage,
    host_cfg: &Config,
) -> Option<&'a youtube::YouTube> {
    ensure_player(yt_player, "[youtube] opened", "YouTube", || {
        let profile_dir = host_cfg.data_dir.join("webview2");
        youtube::YouTube::start(stage, host_cfg.width, host_cfg.height, &profile_dir)
    })
}

fn start_apple_music<'a>(
    am_player: &'a mut Option<apple_music::AppleMusic>,
    stage: &Stage,
    host_cfg: &Config,
) -> Option<&'a apple_music::AppleMusic> {
    ensure_player(am_player, "[apple music] opened", "Apple Music", || {
        let profile_dir = host_cfg.data_dir.join("webview2-apple-music");
        apple_music::AppleMusic::start(stage, host_cfg.width, host_cfg.height, &profile_dir)
    })
}

fn start_youtube_music<'a>(
    ytm_player: &'a mut Option<youtube_music::YouTubeMusic>,
    stage: &Stage,
    host_cfg: &Config,
) -> Option<&'a youtube_music::YouTubeMusic> {
    ensure_player(ytm_player, "[youtube music] opened", "YouTube Music", || {
        let profile_dir = host_cfg.data_dir.join("webview2");
        youtube_music::YouTubeMusic::start(stage, host_cfg.width, host_cfg.height, &profile_dir)
    })
}

fn start_spotify<'a>(
    sp_player: &'a mut Option<spotify::Spotify>,
    stage: &Stage,
    host_cfg: &Config,
) -> Option<&'a spotify::Spotify> {
    ensure_player(sp_player, "[spotify] opened", "Spotify", || {
        let profile_dir = host_cfg.data_dir.join("webview2-spotify");
        spotify::Spotify::start(stage, host_cfg.width, host_cfg.height, &profile_dir)
    })
}

fn youtube_heard(yt_state: &youtube::State) -> play_log::Heard<'_> {
    let activity = match yt_state.state {
        1 => play_log::Doing::Playing,
        3 | -1 => play_log::Doing::Loading,
        _ => play_log::Doing::Paused,
    };
    play_log::Heard { doing: activity, track: yt_state.video.as_deref(), position: yt_state.time }
}

// ---- 啟動階段記錄 ----

fn log_startup(game_bridge: &BridgeMapping, frame_pipe: Option<&Pipeline>, screen_frame_at_start: u64) -> bool {
    let plugin_block = &game_bridge.bridge().plugin;
    let connected = plugin_block.pid.load(Ordering::Relaxed) != 0;
    let captured = frame_pipe.is_some_and(|pipe| pipe.capture.frames.load(Ordering::Relaxed) > 0);
    let drawing = plugin_block.screen_frame.load(Ordering::Relaxed) != screen_frame_at_start;
    for (reached, stage) in [
        (connected, "game: connected"),
        (captured, "host: first frame captured"),
        (drawing, "game: drawing YestPlay on the truck's screen"),
    ] {
        if reached {
            startup::mark(stage);
        }
    }
    !(connected && captured && drawing)
}

// ---- 駕駛室頁面訊息 ----

#[derive(Debug, PartialEq, serde::Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum PageMessage {
    Ready,
    Startup { stage: String },
    Guidance { line: String },
    Yestplay { open: bool },
    Wallpaper { id: String },
    TruckStrip { strip: settings::TruckStrip },
    Equalizer {
        #[serde(flatten)]
        equalizer: speakers::Equalizer,
        #[serde(default)]
        custom: bool,
    },

    Spectrum { on: bool },
    Brightness { level: f32 },
    CursorLight { light: bool },
    CursorArea { area: cursor::Area },
    Youtube { command: youtube::Command },
    Spotify { command: spotify::Command },
    AppleMusic { command: apple_music::Command },
    YoutubeMusic { command: youtube_music::Command },
    Typing { selection: u32 },
    TypingEnglish { english: bool },
    Route { id: u32, action: PageRouteAction, node: Option<String> },
    Routes { id: u32, node: String, also: Option<String> },
    Follow { id: u32, index: usize },
    Detours { id: u32, nodes: Vec<String> },
}

struct Following {
    id: u32,
    handover: handover::Handover,
    positions: Vec<[f32; 2]>,
    answered: Option<(Instant, Option<u32>)>,
}

const FOLLOWING: u32 = 1 << 31;

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum PageRouteAction {
    AddStop,
    Go,
    End,
    RemoveStop,
}

impl From<PageRouteAction> for yestplay_shared::RouteAction {
    fn from(requested: PageRouteAction) -> Self {
        match requested {
            PageRouteAction::AddStop => Self::AddStop,
            PageRouteAction::Go => Self::Go,
            PageRouteAction::End => Self::End,
            PageRouteAction::RemoveStop => Self::RemoveStop,
        }
    }
}

fn parse_page_message(raw: &str) -> Option<PageMessage> {
    match serde_json::from_str(raw) {
        Ok(parsed) => Some(parsed),
        Err(_) => None,
    }
}

// ---- 寄往頁面的訊息 ----

fn yestplay_message(should_open: bool) -> String {
    json_text(serde_json::json!({ "type": "yestplay", "open": should_open }))
}

fn followed_message(id: u32, is_following: bool, reply: &str) -> String {
    json_text(serde_json::json!({ "type": "followed", "id": id, "follows": is_following, "answer": reply }))
}

fn cursor_message(host_draws: bool) -> String {
    json_text(serde_json::json!({ "type": "cursor", "host": host_draws }))
}

fn game_message(alive: bool) -> String {
    json_text(serde_json::json!({ "type": "game", "running": alive }))
}

fn game_shown_message(window_visible: bool) -> String {
    json_text(serde_json::json!({ "type": "gameShown", "shown": window_visible }))
}

fn truckersmp_message(enabled: bool, kind: Option<yestplay_setup::game::Kind>) -> String {
    json_text(serde_json::json!({ "type": "truckersmp", "on": enabled, "game": kind }))
}

const NEARBY_POST_EVERY: Duration = Duration::from_millis(33);

fn nearby_message(snapshot: Option<&yestplay_shared::Nearby>) -> String {
    match snapshot {
        None => json_text(serde_json::json!({ "type": "nearby", "server": null, "local": null, "players": [] })),
        Some(snapshot) => {
            let players: Vec<serde_json::Value> = snapshot
                .players()
                .iter()
                .map(|other| serde_json::json!([other.id, other.x, other.z, other.heading]))
                .collect();
            json_text(serde_json::json!({
                "type": "nearby",
                "server": snapshot.server,
                "local": snapshot.local,
                "players": players,
            }))
        }
    }
}

fn stops_message(
    route_id: Option<u32>,
    node_uids: Option<&[u64]>,
    via_uids: &[u64],
    hidden_uids: &[u64],
) -> String {
    let mut stops: Vec<usize> = Vec::new();
    if let Some(route_nodes) = node_uids {
        for uid in via_uids {
            if hidden_uids.contains(uid) {
                continue;
            }
            if let Some(at) = route_nodes.iter().position(|node| node == uid)
                && at + 1 < route_nodes.len()
            {
                stops.push(at);
            }
        }
    }
    stops.sort_unstable();
    stops.dedup();
    json_text(serde_json::json!({ "type": "routeStops", "id": route_id, "stops": stops }))
}

const MOST_KEYBIND_PRESSES: u32 = 10;

fn keybind_message(bind: Keybind, is_hold: bool) -> String {
    let action = match (is_hold, bind) {
        (false, Keybind::VolumeUp) => "volumeUp",
        (false, Keybind::VolumeDown) => "volumeDown",
        (true, Keybind::VolumeUp) => "nextTrack",
        (true, Keybind::VolumeDown) => "previousTrack",
        (_, Keybind::PlayPause) => "playPause",
        (_, Keybind::BrightnessDown) => "brightnessDown",
        (_, Keybind::BrightnessUp) => "brightnessUp",
    };
    json_text(serde_json::json!({ "type": "keybind", "action": action }))
}

fn screen_message(layout_id: u32) -> String {
    let layouts = screen_layouts();
    let id = (layout_id as usize).checked_sub(1).and_then(|index| layouts.get(index)).map(|entry| entry.id);
    json_text(serde_json::json!({ "type": "screen", "layout": id }))
}

fn settings_message(settings_value: &settings::Settings) -> String {
    json_text(serde_json::json!({
        "type": "settings",
        "truckStrip": settings_value.screen.truck_strip,
        "wallpaper": settings_value.look.wallpaper,
        "iconSet": settings_value.look.icon_set,
        "iconStyle": settings_value.look.icon_style,
        "equalizer": settings_value.sound.equalizer.clamped(),
        "equalizerCustom": settings_value.sound.custom,
        "buildings": settings_value.map.buildings,
        "roads": settings_value.map.roads,
        "language": settings_value.language.as_ref().map(|code| code.as_str()),
        "apps": settings_value.apps,
    }))
}

fn customize_list_message(listed_custom: &customize::Customizations) -> String {
    let mut msg_text = serde_json::to_value(listed_custom).unwrap_or_default();
    msg_text["type"] = "customize".into();
    json_text(msg_text)
}

fn player_messages_for(save: &Player) -> Vec<String> {
    let garages = &save.garages;
    let mut messages = Vec::with_capacity(4);
    messages.push(json_text(
        serde_json::json!({ "type": "garages", "owned": garages.owned, "headquarters": garages.headquarters }),
    ));
    messages.push(json_text(
        serde_json::json!({ "type": "mapBlock", "hvt": save.hvt_map, "language": save.language }),
    ));
    messages.push(json_text(serde_json::json!({ "type": "timeZones", "on": save.time_zones })));
    messages.push(json_text(serde_json::json!({ "type": "units", "mph": save.mph })));
    messages
}

fn rounded_shifts(shifts: &[(usize, f32)]) -> Vec<(usize, f32)> {
    shifts.iter().map(|&(node, shift)| (node, (shift * 100.0).round() / 100.0)).collect()
}

fn route_message_for(change: &RouteUpdate) -> String {
    match change {
        RouteUpdate::Route { id, nodes, .. } => {
            let mut rows: Vec<[f32; 6]> = Vec::with_capacity(nodes.len());
            for node in nodes {
                rows.push([
                    node.position[0],
                    node.position[1],
                    node.forward[0],
                    node.forward[1],
                    node.distance_left,
                    node.height,
                ]);
            }
            json_text(serde_json::json!({ "type": "route", "id": id, "nodes": rows }))
        }
        RouteUpdate::Paths { id, paths, maneuvers, shifts, lane_guides } => {
            let maneuver_rows: Vec<serde_json::Value> = maneuvers
                .iter()
                .map(|(span, maneuver)| {
                    let exit = match maneuver.turn {
                        Turn::Roundabout(exit) => Some(exit),
                        _ => None,
                    };
                    serde_json::json!([span, maneuver.turn.name(), maneuver.angle.round(), exit])
                })
                .collect();
            let shift_rows = rounded_shifts(shifts);
            // 行車線高亮：[span, 轉向 span, 證據, [[起偏差, 訖偏差, 首選, 專用], …]]
            let lane_rows: Vec<serde_json::Value> = lane_guides
                .iter()
                .map(|guide| {
                    let bands: Vec<serde_json::Value> = guide
                        .bands
                        .iter()
                        .map(|band| {
                            serde_json::json!([
                                (band.from_delta * 100.0).round() / 100.0,
                                (band.to_delta * 100.0).round() / 100.0,
                                band.preferred,
                                band.dedicated
                            ])
                        })
                        .collect();
                    serde_json::json!([guide.span, guide.maneuver_span, guide.proof.name(), bands])
                })
                .collect();
            json_text(serde_json::json!({
                "type": "routePaths",
                "id": id,
                "paths": paths,
                "maneuvers": maneuver_rows,
                "shifts": shift_rows,
                "lanes": lane_rows
            }))
        }
        RouteUpdate::Offered { id, index, route } => {
            let nodes: Vec<[f32; 4]> = route
                .nodes
                .iter()
                .zip(&route.ways.forward)
                .map(|(at, way)| [at[0], at[1], way[0], way[1]])
                .collect();
            let paths: Vec<_> =
                route.ways.junctions.iter().map(|junction| (junction.span, &junction.path)).collect();
            let shift_rows = rounded_shifts(&route.ways.shifts);
            json_text(serde_json::json!({
                "type": "offeredWays",
                "id": id,
                "index": index,
                "nodes": nodes,
                "paths": paths,
                "shifts": shift_rows
            }))
        }
        RouteUpdate::Next(next) => json_text(serde_json::json!({ "type": "routeNext", "next": next })),
        RouteUpdate::None => json_text(serde_json::json!({ "type": "route", "id": null, "nodes": null })),
    }
}

// ---- 語言標籤 ----

pub(crate) fn is_language_tag(candidate: &str) -> bool {
    let mut parts = candidate.split('-');
    let language = parts.next().unwrap_or_default();
    if !(2..=3).contains(&language.len()) || !language.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    let mut extra = 0usize;
    for part in parts {
        extra += 1;
        if extra > 2 || !(2..=4).contains(&part.len()) || !part.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{PageMessage, PageRouteAction, parse_page_message, screen_message, settings_message};

    #[test]
    fn 語言標籤只接受語言加最多兩段 () {
        for tag in ["tr", "de", "en-GB", "pt-PT", "es-419", "sr-Latn", "zh-TW", "zh-Hans-CN", "fil"] {
            assert!(super::is_language_tag(tag), "{tag}");
        }
        for tag in ["", "d", "tr&x=1", "de_DE", "de-", "-de", "de-DE-x-y", "de-ABCDE", "de DE", "deutsch"] {
            assert!(!super::is_language_tag(tag), "{tag}");
        }
    }

    #[test]
    fn 一般啟動的遊戲不算管理員權限 () {
        use windows::Win32::System::Threading::GetCurrentProcessId;
        assert!(!super::is_elevated(0));

        // 安全：單純查詢本程序識別碼。
        let this = unsafe { GetCurrentProcessId() };
        assert!(!super::is_elevated(this));
    }

    #[test]
    #[ignore]
    fn 列出各程序是否以管理員權限運行 () {
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
        };

        // 安全：快照項目已設定大小，逐項走訪。
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
            let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
            while more {
                let length = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
                let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
                println!("{:>6} {:<5} {name}", entry.th32ProcessID, super::is_elevated(entry.th32ProcessID));
                more = Process32NextW(snapshot, &mut entry).is_ok();
            }
        }
    }

    #[test]
    fn 遊戲視窗顯示時不論是否在最前都算顯示 () {
        use windows::Win32::System::Threading::GetCurrentProcessId;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_HIDE, SW_MINIMIZE, SW_SHOWNOACTIVATE, ShowWindow, WINDOW_EX_STYLE,
            WS_OVERLAPPEDWINDOW,
        };
        use windows::core::w;

        // 安全：單純查詢本程序識別碼。
        let this = unsafe { GetCurrentProcessId() };

        assert!(super::is_shown(0));

        assert!(!super::is_shown(this));

        // 安全：測試自建視窗，顯示、最小化、隱藏與銷毀均在此完成。
        unsafe {
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("game"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                200,
                100,
                None,
                None,
                None,
                None,
            )
            .unwrap();

            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            assert!(super::is_shown(this));
            let _ = ShowWindow(window, SW_MINIMIZE);
            assert!(!super::is_shown(this));
            let _ = ShowWindow(window, SW_HIDE);
            assert!(!super::is_shown(this));
            let _ = DestroyWindow(window);
        }
    }

    #[test]
    fn 玩家停靠點排除自家途徑點與目的地 () {
        let route = [10, 11, 12, 13, 14, 15];

        let msg_text = super::stops_message(Some(7), Some(&route), &[13, 11, 12, 15, 99], &[11]);
        assert_eq!(msg_text, r#"{"id":7,"stops":[2,3],"type":"routeStops"}"#);

        assert_eq!(super::stops_message(None, None, &[13], &[]), r#"{"id":null,"stops":[],"type":"routeStops"}"#);
    }

    #[test]
    fn 讀取駕駛室頁面訊息 () {
        assert_eq!(parse_page_message(r#"{"type":"ready"}"#), Some(PageMessage::Ready));

        assert_eq!(parse_page_message(r#"{"type":"media","source":"AppleMusic.exe","action":"playPause"}"#), None);
        assert_eq!(
            parse_page_message(r#"{"type":"startup","stage":"power splash"}"#),
            Some(PageMessage::Startup { stage: "power splash".into() })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"yestplay","open":false}"#),
            Some(PageMessage::Yestplay { open: false })
        );
        assert_eq!(parse_page_message(r#"{"type":"yestplay"}"#), None);
        assert_eq!(
            parse_page_message(r#"{"type":"brightness","level":0.4}"#),
            Some(PageMessage::Brightness { level: 0.4 })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"wallpaper","id":"custom:Dusk"}"#),
            Some(PageMessage::Wallpaper { id: "custom:Dusk".into() })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"truckStrip","strip":"off"}"#),
            Some(PageMessage::TruckStrip { strip: crate::settings::TruckStrip::Off })
        );
        assert_eq!(parse_page_message(r#"{"type":"truckStrip","strip":"sideways"}"#), None);
        assert_eq!(
            parse_page_message(r#"{"type":"equalizer","bass":-3,"mid":0,"treble":2,"custom":true}"#),
            Some(PageMessage::Equalizer {
                equalizer: crate::speakers::Equalizer { bass: -3, mid: 0, treble: 2 },
                custom: true
            })
        );

        assert_eq!(
            parse_page_message(r#"{"type":"equalizer","bass":4}"#),
            Some(PageMessage::Equalizer {
                equalizer: crate::speakers::Equalizer { bass: 4, mid: 0, treble: 0 },
                custom: false
            })
        );
        assert_eq!(parse_page_message(r#"{"type":"equalizer","bass":400}"#), None);
        assert_eq!(parse_page_message(r#"{"type":"spectrum","on":true}"#), Some(PageMessage::Spectrum { on: true }));
        assert_eq!(
            parse_page_message(r#"{"type":"cursorLight","light":true}"#),
            Some(PageMessage::CursorLight { light: true })
        );
        assert_eq!(
            parse_page_message(
                r#"{"type":"cursorArea","area":{"left":2,"top":2,"right":1278,"bottom":718,"radius":76.7}}"#
            ),
            Some(PageMessage::CursorArea {
                area: crate::cursor::Area { left: 2.0, top: 2.0, right: 1278.0, bottom: 718.0, radius: 76.7 }
            })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"route","id":3,"action":"addStop","node":"478ef4c4cd160002"}"#),
            Some(PageMessage::Route { id: 3, action: PageRouteAction::AddStop, node: Some("478ef4c4cd160002".into()) })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"route","id":4,"action":"end"}"#),
            Some(PageMessage::Route { id: 4, action: PageRouteAction::End, node: None })
        );
        assert_eq!(parse_page_message(r#"{"type":"route","id":5,"action":"teleport"}"#), None);
        assert_eq!(
            parse_page_message(r#"{"type":"typing","selection":3}"#),
            Some(PageMessage::Typing { selection: 3 })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"youtube","command":{"action":"pause"}}"#),
            Some(PageMessage::Youtube { command: crate::youtube::Command::Pause })
        );
        assert_eq!(parse_page_message(r#"{"type":"other"}"#), None);
        assert_eq!(parse_page_message("not json"), None);
    }

    #[test]
    fn 同一工作階段只容許一個實例 () {
        let name = windows::core::w!(r"Local\YestPlay.Instance.Test");
        let first = super::Instance::claim_named(name).expect("the first claims it");
        assert!(super::Instance::claim_named(name).is_none(), "a second must not");
        drop(first);
        assert!(super::Instance::claim_named(name).is_some(), "once let go, it can be claimed again");
    }

    #[test]
    fn 向頁面報告周邊玩家 () {
        use yestplay_shared::{Nearby, NearbyPlayer};
        let mut nearby = Nearby { frame: 9, server: 4, local: 113, count: 1, ..Nearby::default() };
        nearby.players[0] = NearbyPlayer { id: 7, heading: 0.25, x: -6175.5, z: 2139.0 };
        assert_eq!(
            super::nearby_message(Some(&nearby)),
            r#"{"local":113,"players":[[7,-6175.5,2139.0,0.25]],"server":4,"type":"nearby"}"#
        );
        assert_eq!(super::nearby_message(None), r#"{"local":null,"players":[],"server":null,"type":"nearby"}"#);
    }

    #[test]
    fn 找出程序已載入的模組 () {
        use super::has_module;
        let me = std::process::id();
        assert!(has_module(me, &["NTDLL.dll"]));
        assert!(!has_module(me, &["core_ets2mp.dll"]));
        assert!(!has_module(0, &["ntdll.dll"]));
    }

    #[test]
    fn 程序仍在運行才算遊戲運行中 () {
        use super::is_running;
        assert!(!is_running(0));
        assert!(is_running(std::process::id()));

        let mut ended = std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        let pid = ended.id();
        ended.wait().unwrap();
        assert!(!is_running(pid));
    }

    #[test]
    fn 心跳持續移動才算遊戲存活 () {
        use std::time::{Duration, Instant};
        let start = Instant::now() + Duration::from_secs(60);
        let mut liveness = super::Liveness::default();

        assert!(!liveness.update(500, start));
        assert!(!liveness.update(500, start + Duration::from_secs(1)));

        assert!(liveness.update(560, start + Duration::from_secs(2)));
        assert!(liveness.update(560, start + Duration::from_secs(4)));

        assert!(!liveness.update(560, start + Duration::from_secs(2) + super::GAME_TIMEOUT));

        assert!(liveness.update(3, start + Duration::from_secs(20)));
    }

    #[test]
    fn 開關請求只傳遞最新一次 () {
        let request = super::OpenRequest::default();
        assert_eq!(request.take(), None);
        request.request(false);
        request.request(true);
        assert_eq!(request.take(), Some(true));
        assert_eq!(request.take(), None);
        request.request(false);
        assert_eq!(request.take(), Some(false));
        assert_eq!(super::yestplay_message(true), r#"{"open":true,"type":"yestplay"}"#);
    }

    #[test]
    fn 伴隨視窗登入請求只傳遞最新一次 () {
        use super::{AccountAction, AccountRequests};
        let requests = AccountRequests::default();
        assert_eq!(requests.youtube.take(), None);
        requests.youtube.request(AccountAction::SignOut);
        requests.youtube.request(AccountAction::SignIn);
        requests.spotify.request(AccountAction::Check);
        assert_eq!(requests.youtube.take(), Some(AccountAction::SignIn));
        assert_eq!(requests.youtube.take(), None);
        assert_eq!(requests.spotify.take(), Some(AccountAction::Check));
        assert_eq!(requests.spotify.take(), None);

        let health = super::Status { youtube_signed_in: Some(true), youtube_signing_in: false, ..Default::default() };
        let json = serde_json::to_value(&health).unwrap();
        assert_eq!((json["youtubeSignedIn"].as_bool(), json["youtubeSigningIn"].as_bool()), (Some(true), Some(false)));
        let health = super::Status { spotify_signed_in: Some(false), spotify_signing_in: true, ..Default::default() };
        let json = serde_json::to_value(&health).unwrap();
        assert_eq!((json["spotifySignedIn"].as_bool(), json["spotifySigningIn"].as_bool()), (Some(false), Some(true)));
        let health =
            super::Status { apple_music_signed_in: Some(true), apple_music_signing_in: true, ..Default::default() };
        let json = serde_json::to_value(&health).unwrap();
        let am_player = (json["appleMusicSignedIn"].as_bool(), json["appleMusicSigningIn"].as_bool());
        assert_eq!(am_player, (Some(true), Some(true)));
    }

    #[test]
    fn 向伴隨視窗報告車機開關狀態 () {
        let health = super::Status { yestplay_open: Some(false), ..Default::default() };
        let json = serde_json::to_value(&health).unwrap();
        assert_eq!(json["yestplayOpen"], serde_json::json!(false));
        let unknown = serde_json::to_value(super::Status::default()).unwrap();
        assert_eq!(unknown["yestplayOpen"], serde_json::Value::Null);
    }

    #[test]
    fn 向頁面報告資訊條桌布與圖示設定 () {
        let mut settings_value = crate::settings::Settings::default();
        let msg_text: serde_json::Value = serde_json::from_str(&settings_message(&settings_value)).unwrap();
        assert_eq!(
            msg_text,
            serde_json::json!({
                "type": "settings",
                "truckStrip": "auto",
                "wallpaper": null,
                "iconSet": null,
                "iconStyle": "auto",
                "equalizer": { "bass": 0, "mid": 0, "treble": 0 },
                "equalizerCustom": false,
                "buildings": true,
                "roads": true,
                "language": null,
                "apps": { "music": true, "spotify": true, "youtube": true, "youtubeMusic": true },
            })
        );
        settings_value.screen.truck_strip = crate::settings::TruckStrip::Off;
        settings_value.sound.equalizer = crate::speakers::Equalizer { bass: -9, mid: 2, treble: 6 };
        settings_value.look.wallpaper = Some("custom:Dusk".into());
        settings_value.look.icon_set = Some("Retro".into());
        settings_value.language = crate::settings::LanguageCode::new("de_de");
        let msg_text: serde_json::Value = serde_json::from_str(&settings_message(&settings_value)).unwrap();
        assert_eq!(msg_text["truckStrip"], "off");
        assert_eq!(msg_text["language"], "de_de");
        assert_eq!(msg_text["wallpaper"], "custom:Dusk");
        assert_eq!(msg_text["iconSet"], "Retro");

        assert_eq!(msg_text["equalizer"], serde_json::json!({ "bass": -6, "mid": 2, "treble": 6 }));

        assert_eq!(settings_value.sound.playing(), crate::speakers::Equalizer::default());
        settings_value.sound.custom = true;
        assert_eq!(settings_value.sound.playing(), crate::speakers::Equalizer { bass: -6, mid: 2, treble: 6 });
    }

    #[test]
    fn 向頁面報告玩家桌布與圖示集 () {
        let listed_custom = crate::customize::Customizations {
            wallpapers: vec![crate::customize::Wallpaper {
                id: "custom:Dusk".into(),
                name: "Dusk".into(),
                dark: Some("wallpapers/Dusk.dark.jpg".into()),
                light: None,
            }],
            icon_sets: vec![crate::customize::IconSet {
                name: "Retro".into(),
                icons: [(
                    "youtubeMusic",
                    crate::customize::Icon { light: None, dark: Some("icons/Retro/youtube-music.dark.png".into()) },
                )]
                .into(),
            }],
        };
        let msg_text: serde_json::Value = serde_json::from_str(&super::customize_list_message(&listed_custom)).unwrap();
        assert_eq!(
            msg_text,
            serde_json::json!({
                "type": "customize",
                "wallpapers": [{ "id": "custom:Dusk", "name": "Dusk", "dark": "wallpapers/Dusk.dark.jpg", "light": null }],
                "iconSets": [{ "name": "Retro", "icons": { "youtubeMusic": { "light": null, "dark": "icons/Retro/youtube-music.dark.png" } } }],
            })
        );
    }

    #[test]
    fn 玩家存檔訊息列出車庫與受阻地圖 () {
        let player_ref = crate::player::Player {
            garages: yestplay_mapdata::save::Garages {
                owned: ["calais".to_owned(), "dover".to_owned()].into(),
                headquarters: Some("calais".into()),
            },
            hvt_map: true,
            language: Some("tr_tr".into()),
            time_zones: true,
            mph: Some(true),
        };
        assert_eq!(
            super::player_messages_for(&player_ref),
            [
                r#"{"headquarters":"calais","owned":["calais","dover"],"type":"garages"}"#,
                r#"{"hvt":true,"language":"tr_tr","type":"mapBlock"}"#,
                r#"{"on":true,"type":"timeZones"}"#,
                r#"{"mph":true,"type":"units"}"#
            ]
        );
    }

    #[test]
    fn 路線訊息帶有節點與進度 () {
        use crate::route::{RouteNode, RouteUpdate};
        use yestplay_mapdata::junctions::{Maneuver, Turn};
        let node = RouteNode { position: [1.0, 2.0], height: 3.0, forward: [0.0, -1.0], uid: 7, distance_left: 1500.0 };
        assert_eq!(
            super::route_message_for(&RouteUpdate::Route { id: 5, nodes: vec![node], waypoints: vec![] }),
            r#"{"id":5,"nodes":[[1.0,2.0,0.0,-1.0,1500.0,3.0]],"type":"route"}"#
        );
        assert_eq!(super::route_message_for(&RouteUpdate::Next(3)), r#"{"next":3,"type":"routeNext"}"#);
        assert_eq!(
            super::route_message_for(&RouteUpdate::Paths {
                id: 5,
                paths: vec![(2, vec![[1.0, 2.0], [3.0, 4.0]])],
                maneuvers: vec![
                    (2, Maneuver { turn: Turn::Roundabout(3), angle: -89.6 }),
                    (7, Maneuver { turn: Turn::ExitRight, angle: 17.2 }),
                ],
                shifts: vec![(3, 6.5)],
                lane_guides: vec![yestplay_mapdata::junctions::LaneGuide {
                    span: 6,
                    maneuver_span: 7,
                    proof: yestplay_mapdata::junctions::LaneProof::Matched,
                    bands: vec![yestplay_mapdata::junctions::LaneBand {
                        from_delta: 4.5,
                        to_delta: 4.5,
                        preferred: true,
                        dedicated: true,
                    }],
                }],
            }),
            r#"{"id":5,"lanes":[[6,7,"matched",[[4.5,4.5,true,true]]]],"maneuvers":[[2,"roundabout",-90.0,3],[7,"exit-right",17.0,null]],"paths":[[2,[[1.0,2.0],[3.0,4.0]]]],"shifts":[[3,6.5]],"type":"routePaths"}"#
        );
        assert_eq!(super::route_message_for(&RouteUpdate::None), r#"{"id":null,"nodes":null,"type":"route"}"#);
    }

    #[test]
    fn 候選路線帶有繪製所需資料 () {
        use crate::route::{OfferedWays, RouteUpdate};
        use yestplay_mapdata::junctions::{Junction, Ways};
        let junction = Junction { span: 0, path: vec![[1.0, 2.0], [3.0, 4.0]], maneuver: None };
        let ways = Ways { junctions: vec![junction], shifts: vec![(1, 6.504)], forward: vec![[0.0, -1.0], [1.0, 0.0]], lane_guides: Vec::new() };
        let route = OfferedWays { nodes: vec![[1.0, 2.0], [3.0, 4.0]], ways };
        assert_eq!(
            super::route_message_for(&RouteUpdate::Offered { id: 7, index: 1, route }),
            r#"{"id":7,"index":1,"nodes":[[1.0,2.0,0.0,-1.0],[3.0,4.0,1.0,0.0]],"paths":[[0,[[1.0,2.0],[3.0,4.0]]]],"shifts":[[1,6.5]],"type":"offeredWays"}"#
        );
    }

    #[test]
    fn 螢幕訊息指出版面名稱 () {
        assert_eq!(screen_message(0), r#"{"layout":null,"type":"screen"}"#);
        assert_eq!(screen_message(1), r#"{"layout":"generic","type":"screen"}"#);
        assert_eq!(screen_message(999), r#"{"layout":null,"type":"screen"}"#);
    }

    #[test]
    fn 帳戶請求三種動作都只傳遞一次 () {
        use super::{AccountAction, AccountRequest};
        for action in [AccountAction::SignIn, AccountAction::SignOut, AccountAction::Check] {
            let request = AccountRequest::default();
            assert_eq!(request.take(), None);
            request.request(action);
            assert_eq!(request.take(), Some(action));
            assert_eq!(request.take(), None);
        }
    }

    #[test]
    fn 簡單頁面訊息的形狀固定 () {
        assert_eq!(super::cursor_message(true), r#"{"host":true,"type":"cursor"}"#);
        assert_eq!(super::cursor_message(false), r#"{"host":false,"type":"cursor"}"#);
        assert_eq!(super::game_message(true), r#"{"running":true,"type":"game"}"#);
        assert_eq!(super::game_shown_message(false), r#"{"shown":false,"type":"gameShown"}"#);
        assert_eq!(super::yestplay_message(false), r#"{"open":false,"type":"yestplay"}"#);
        assert_eq!(
            super::followed_message(4, true, "done"),
            r#"{"answer":"done","follows":true,"id":4,"type":"followed"}"#
        );
        assert_eq!(
            super::truckersmp_message(false, None),
            r#"{"game":null,"on":false,"type":"truckersmp"}"#
        );
    }

    #[test]
    fn 按鍵訊息分清按下與長按 () {
        use yestplay_shared::Keybind;
        assert_eq!(super::keybind_message(Keybind::VolumeUp, false), r#"{"action":"volumeUp","type":"keybind"}"#);
        assert_eq!(super::keybind_message(Keybind::VolumeUp, true), r#"{"action":"nextTrack","type":"keybind"}"#);
        assert_eq!(
            super::keybind_message(Keybind::VolumeDown, true),
            r#"{"action":"previousTrack","type":"keybind"}"#
        );
        assert_eq!(super::keybind_message(Keybind::PlayPause, true), r#"{"action":"playPause","type":"keybind"}"#);
        assert_eq!(
            super::keybind_message(Keybind::BrightnessUp, false),
            r#"{"action":"brightnessUp","type":"keybind"}"#
        );
    }

    #[test]
    fn 停靠點排序去重並排除邊界 () {
        let route = [10, 11, 12, 13, 14];
        // 重複、次序顛倒與終點：只留下中間兩站，各一次，升序。
        let msg_text = super::stops_message(Some(2), Some(&route), &[13, 12, 13, 14], &[]);
        assert_eq!(msg_text, r#"{"id":2,"stops":[2,3],"type":"routeStops"}"#);
        // 全部被隱藏時為空。
        assert_eq!(
            super::stops_message(Some(2), Some(&route), &[12, 13], &[12, 13]),
            r#"{"id":2,"stops":[],"type":"routeStops"}"#
        );
        // 空路線與空途徑點都不出錯。
        assert_eq!(super::stops_message(None, Some(&[]), &[], &[]), r#"{"id":null,"stops":[],"type":"routeStops"}"#);
    }

    #[test]
    fn 語言標籤邊界長度 () {
        for tag in ["ab", "abc", "ab-cd", "ab-cde", "ab-cdef", "ab-cd-ef", "ab-12-3456"] {
            assert!(super::is_language_tag(tag), "{tag}");
        }
        for tag in ["a", "abcd", "ab-c", "ab-cdefg", "ab-cd-ef-gh", "ab--cd", "ab-cd-", "12", "a1"] {
            assert!(!super::is_language_tag(tag), "{tag}");
        }
    }

    #[test]
    fn 頁面路線動作轉換對應 () {
        use super::PageRouteAction;
        assert!(matches!(
            yestplay_shared::RouteAction::from(PageRouteAction::AddStop),
            yestplay_shared::RouteAction::AddStop
        ));
        assert!(matches!(yestplay_shared::RouteAction::from(PageRouteAction::Go), yestplay_shared::RouteAction::Go));
        assert!(matches!(yestplay_shared::RouteAction::from(PageRouteAction::End), yestplay_shared::RouteAction::End));
        assert!(matches!(
            yestplay_shared::RouteAction::from(PageRouteAction::RemoveStop),
            yestplay_shared::RouteAction::RemoveStop
        ));
        assert_eq!(
            parse_page_message(r#"{"type":"route","id":6,"action":"removeStop","node":"478ef4c4cd160002"}"#),
            Some(PageMessage::Route { id: 6, action: PageRouteAction::RemoveStop, node: Some("478ef4c4cd160002".into()) })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"follow","id":9,"index":2}"#),
            Some(PageMessage::Follow { id: 9, index: 2 })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"detours","id":3,"nodes":["a","10"]}"#),
            Some(PageMessage::Detours { id: 3, nodes: vec!["a".into(), "10".into()] })
        );
        assert_eq!(parse_page_message(r#"{"type":"follow","id":9}"#), None);
    }

    #[test]
    fn 相同顯示卡識別碼才算相同 () {
        use windows::Win32::Foundation::LUID;
        let a = LUID { LowPart: 7, HighPart: -2 };
        assert!(super::same_luid(a, LUID { LowPart: 7, HighPart: -2 }));
        assert!(!super::same_luid(a, LUID { LowPart: 8, HighPart: -2 }));
        assert!(!super::same_luid(a, LUID { LowPart: 7, HighPart: 0 }));
    }
}
