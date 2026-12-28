//! 應用程式總調度：伴隨視窗（Tauri）與駕駛室介面主機（獨立執行緒）在此
//! 組裝。開啟鏈的先後次序有實機含義——管理員複製模式、單一實例、記錄啟動、
//! 視窗建立、主機執行緒啟動——重寫時逐項保留，不得調換。

// 正式建置不開主控台視窗。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod customize;
mod maps;
mod setup;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use setup::SetupStore;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WebviewWindow};
use yestplay_host::maps::SetUpGame;
use yestplay_host::settings::{Settings, SettingsFile, SharedSettings};
use yestplay_host::{
    AccountAction, AccountRequest, AccountRequests, BrowserGone, Config, Content, OpenRequest, SCREEN_HEIGHT,
    SCREEN_WIDTH, Status,
};

// ── 共享狀態 ────────────────────────────────────────────────────────────────

/// 駕駛室主機的監督執行緒與其停止旗標。
struct Host {
    stop_flag: Arc<AtomicBool>,
    supervisor: Option<JoinHandle<()>>,
}

/// 伴隨視窗要求開啟或關閉車上螢幕的 YuTruck。開關狀態本身由駕駛室頁面
/// 擁有（側欄按鈕、互動鍵等亦可改變），主機經狀態回報。
struct YestplayOpen(Arc<OpenRequest>);

/// 伴隨視窗發出的帳戶登入／登出／檢查請求，交主機處理。
struct Accounts(Arc<AccountRequests>);

/// 玩家設定：存於磁碟、由主機執行緒即時套用、經伴隨視窗修改。
/// 欄位供 `customize` 模組在移除素材時同步外觀設定，不可改名。
struct SettingsStore {
    file: SettingsFile,
    shared: Arc<SharedSettings>,
}

/// 伴隨視窗先隱藏，待頁面畫出第一屏（`companion_ready`）才顯示，避免載入
/// 期間白屏；超過這段時間仍未就緒便照樣顯示。
const WINDOW_FALLBACK_DELAY: Duration = Duration::from_secs(8);

// ── 視窗命令 ────────────────────────────────────────────────────────────────

/// 伴隨頁面已畫出第一屏：顯示視窗並取得焦點（只做一次）。
#[tauri::command]
fn companion_ready(window: WebviewWindow) {
    if !window.is_visible().unwrap_or(false) {
        yestplay_host::startup::mark("app: window shown");
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// 伴隨視窗是否位於最前。以 Windows 的判斷為準：頁面自己的焦點查詢在
/// 視窗被其他視窗蓋住升起時仍會誤報。
#[tauri::command]
fn window_in_front(window: WebviewWindow) -> bool {
    window.hwnd().is_ok_and(|window| yestplay_host::in_front(window.0 as isize))
}

/// 伴隨頁面的房間場景被凍結或恢復，記入記錄以便分辨其效能成本。
#[tauri::command]
fn room_held(held: bool) {
    yestplay_host::log!("companion: {}", if held { "behind, its room held still" } else { "in front, its room going" });
}

#[tauri::command]
fn set_yestplay_open(open: bool, request: State<YestplayOpen>) {
    request.0.request(open);
}

// ── 帳戶命令 ────────────────────────────────────────────────────────────────

/// 把一項帳戶動作派給主機：`pick` 選出服務（YouTube／Spotify／Apple Music）。
fn dispatch_account(
    accounts: &Accounts,
    pick: fn(&AccountRequests) -> &AccountRequest,
    action: AccountAction,
) {
    pick(&accounts.0).request(action);
}

/// 在桌面開窗進行 YouTube 的 Google 登入，結果經狀態回報。
#[tauri::command]
fn youtube_sign_in(accounts: State<Accounts>) {
    dispatch_account(&accounts, |all| &all.youtube, AccountAction::SignIn);
}

/// 登出 YouTube。
#[tauri::command]
fn youtube_sign_out(accounts: State<Accounts>) {
    dispatch_account(&accounts, |all| &all.youtube, AccountAction::SignOut);
}

/// 隱藏執行 YouTube 以確認登入狀態。
#[tauri::command]
fn youtube_check(accounts: State<Accounts>) {
    dispatch_account(&accounts, |all| &all.youtube, AccountAction::Check);
}

/// 在桌面開窗進行 Spotify 登入，結果經狀態回報。
#[tauri::command]
fn spotify_sign_in(accounts: State<Accounts>) {
    dispatch_account(&accounts, |all| &all.spotify, AccountAction::SignIn);
}

/// 登出 Spotify。
#[tauri::command]
fn spotify_sign_out(accounts: State<Accounts>) {
    dispatch_account(&accounts, |all| &all.spotify, AccountAction::SignOut);
}

/// 隱藏執行 Spotify 網頁播放器以確認登入狀態。
#[tauri::command]
fn spotify_check(accounts: State<Accounts>) {
    dispatch_account(&accounts, |all| &all.spotify, AccountAction::Check);
}

/// 在桌面開窗進行 Apple Music 的 Apple 登入，結果經狀態回報。
#[tauri::command]
fn apple_music_sign_in(accounts: State<Accounts>) {
    dispatch_account(&accounts, |all| &all.apple_music, AccountAction::SignIn);
}

/// 登出 Apple Music。
#[tauri::command]
fn apple_music_sign_out(accounts: State<Accounts>) {
    dispatch_account(&accounts, |all| &all.apple_music, AccountAction::SignOut);
}

/// 隱藏執行 Apple Music 網頁播放器以確認登入狀態。
#[tauri::command]
fn apple_music_check(accounts: State<Accounts>) {
    dispatch_account(&accounts, |all| &all.apple_music, AccountAction::Check);
}

// ── 外部連結與雜項命令 ──────────────────────────────────────────────────────

/// YuTruck 自家的支援頁地址，固定於此，伴隨視窗不能藉此開啟其他地址。
/// 自家頁面尚未定址，暫留空字串：空字串時不開啟任何頁面，定址後只改此處。
const SUPPORT_PAGE_URL: &str = "https://yestplay.yungaming-yu.workers.dev/";

#[tauri::command]
fn open_support_page() {
    if !SUPPORT_PAGE_URL.is_empty() {
        yestplay_host::browser::open(SUPPORT_PAGE_URL);
    }
}

/// 官網版本檔地址（`version.json`）。官網定址後填入完整 https 地址，
/// 例如 `https://example.com/version.json`；留空時不做任何更新檢查。
/// 版本檔格式：`{"version":"2.6.0","url":"https://…/YuTruck-2.6.0-setup.exe","notes":"…"}`，
/// `url` 與 `notes` 可留空。
const UPDATE_VERSION_URL: &str = "https://yestplay.yungaming-yu.workers.dev/version.json";

/// 更新檢查間隔：啟動後不久先查一次，其後每六小時再查。
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// 啟動後等伴隨視窗站穩才首次檢查，避免與開啟鏈搶資源。
const UPDATE_FIRST_DELAY: Duration = Duration::from_secs(5);

/// 背景更新檢查：定期讀取官網 `version.json`，發現比本版新的版本時彈出
/// 通知詢問是否前往下載；同一版本在本次執行只通知一次。檢查失敗
/// （無網絡、版本檔格式不符）一律靜默略過，絕不打擾玩家。
fn spawn_update_check() {
    if UPDATE_VERSION_URL.is_empty() {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(UPDATE_FIRST_DELAY);
        let mut notified: Option<String> = None;
        loop {
            check_for_update(&mut notified);
            std::thread::sleep(UPDATE_CHECK_INTERVAL);
        }
    });
}

/// 查一次官網版本檔；有新版且未通知過才彈通知。
fn check_for_update(notified: &mut Option<String>) {
    let response = ureq::get(UPDATE_VERSION_URL)
        .timeout(Duration::from_secs(10))
        .call();
    let Ok(response) = response else { return };
    let Ok(info) = response.into_json::<serde_json::Value>() else { return };
    let Some(latest) = info["version"].as_str() else { return };
    let (Some(latest_core), Some(current_core)) =
        (parse_version(latest), parse_version(env!("CARGO_PKG_VERSION")))
    else {
        return;
    };
    if latest_core <= current_core || notified.as_deref() == Some(latest) {
        return;
    }
    *notified = Some(latest.to_owned());
    yestplay_host::log!("[update] version {latest} is available");
    let notes = info["notes"].as_str().filter(|text| !text.is_empty());
    if yestplay_host::ask_update(latest, notes) {
        // 只開啟 https 下載地址，避免版本檔被竄改時開啟任意地址。
        if let Some(url) = info["url"].as_str().filter(|url| url.starts_with("https://")) {
            yestplay_host::browser::open(url);
        }
    }
}

/// 把 `2.6.0` 或 `2.6.1-yux2004` 解析成可比較的三段數字；格式不符回 `None`。
fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let core = text.split('-').next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

#[cfg(test)]
mod update_tests {
    use super::parse_version;

    #[test]
    fn parses_plain_and_suffixed_versions() {
        assert_eq!(parse_version("2.6.0"), Some((2, 6, 0)));
        assert_eq!(parse_version("2.6.1-yux2004"), Some((2, 6, 0)));
        assert!(parse_version("2.7.0") > parse_version("2.6.1-yux2004"));
        assert_eq!(parse_version("2.6"), None);
        assert_eq!(parse_version("latest"), None);
    }
}

/// 伴隨視窗清單底部的外部頁面種類（小寫字串與介面約定）。
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Social {
    YouTube,
    Discord,
    Patreon,
}

impl Social {
    /// 各頁面的固定地址。YuTruck 自家頻道尚未定址，暫全留空字串：
    /// 空字串時不開啟任何頁面，定址後逐項填回。
    fn url(&self) -> &'static str {
        match self {
            Social::YouTube => "",
            Social::Discord => "",
            Social::Patreon => "",
        }
    }
}

/// 關於頁面的出處連結種類（小寫字串與介面約定）。
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum CreditPage {
    Westplay,
    Source,
}

/// 以玩家瀏覽器開啟出處連結：WestPlay 原作與 YuTruck 原始碼。
#[tauri::command]
fn open_credit_page(page: CreditPage) {
    let url = match page {
        CreditPage::Westplay => "https://github.com/enes-less/WestPlay",
        CreditPage::Source => "https://github.com/YungYu163/YuTruck",
    };
    yestplay_host::browser::open(url);
}

/// 以玩家瀏覽器開啟其中一個外部頁面；地址未定（空字串）時不做任何事。
#[tauri::command]
fn open_social(site: Social) {
    let url = site.url();
    if !url.is_empty() {
        yestplay_host::browser::open(url);
    }
}

/// 本次執行的 `app.log` 所在位置（關於頁面顯示）；建立失敗時回 `None`。
#[tauri::command]
fn app_log_place() -> Option<String> {
    yestplay_host::log::place().map(|path| path.display().to_string())
}

/// 依虛擬鍵碼回傳玩家鍵盤上該鍵的名稱（按鍵綁定標籤）；滑鼠鍵或無名鍵回 `None`。
#[tauri::command]
fn key_name(key: u32) -> Option<String> {
    yestplay_host::settings::KeyCode::name(key)
}

#[tauri::command]
fn get_settings(store: State<SettingsStore>) -> Settings {
    store.shared.get()
}

/// 儲存並套用新設定：先存檔、再更新共享設定、最後向所有視窗廣播
/// `settings-changed`，並回傳實際儲存的設定。數值修正見主機設定模組。
#[tauri::command]
fn update_settings(settings: Settings, store: State<SettingsStore>, app: AppHandle) -> Result<Settings, String> {
    store.file.save(&settings).map_err(|e| format!("Couldn't save the settings: {e}"))?;
    store.shared.set(settings.clone());
    let _ = app.emit("settings-changed", &settings);
    Ok(settings)
}

// ── 開啟鏈 ──────────────────────────────────────────────────────────────────

fn main() {
    // 以管理員身分啟動只為把插件複製進遊戲（安裝流程要求）：做完即退出。
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = yestplay_setup::plugin::run_as_administrator_copy(&args) {
        std::process::exit(code);
    }
    // 同一時間只准一個實例：第二個只作提示便結束。必須在記錄啟動之前，
    // 否則第二個實例重建記錄檔會清空正在運行的那份。
    let Some(_instance) = yestplay_host::Instance::claim() else {
        yestplay_host::tell_already_running();
        return;
    };
    yestplay_host::log::init();
    yestplay_host::startup::mark("app: started");
    let open_request = Arc::new(OpenRequest::default());
    let accounts = Arc::new(AccountRequests::default());
    let app = tauri::Builder::default()
        .manage(YestplayOpen(open_request.clone()))
        .manage(Accounts(accounts.clone()))
        .register_asynchronous_uri_scheme_protocol(maps::SCHEME, maps::serve)
        .register_asynchronous_uri_scheme_protocol(maps::CUSTOMIZE_SCHEME, maps::serve_customize)
        .invoke_handler(tauri::generate_handler![
            companion_ready,
            window_in_front,
            room_held,
            set_yestplay_open,
            youtube_sign_in,
            youtube_sign_out,
            youtube_check,
            spotify_sign_in,
            spotify_sign_out,
            spotify_check,
            apple_music_sign_in,
            apple_music_sign_out,
            apple_music_check,
            open_support_page,
            open_social,
            open_credit_page,
            app_log_place,
            customize::customize_list,
            customize::add_wallpapers,
            customize::add_icon_set,
            customize::remove_wallpaper,
            customize::remove_icon_set,
            get_settings,
            update_settings,
            key_name,
            setup::setup_state,
            setup::game_running,
            setup::prepare_maps_again,
            setup::choose_game_folder,
            setup::check_game,
            setup::install_into_game,
            setup::finish_setup,
            setup::uninstall_from_game,
            setup::remove_data,
            setup::leave_pc
        ])
        .setup(move |app| {
            yestplay_host::startup::mark("app: window set up");
            spawn_window_fallback(app);
            let config_dir = app.path().app_config_dir()?;
            let file = SettingsFile::in_dir(&config_dir);
            let shared = Arc::new(SharedSettings::new(file.load()));
            let setup = SetupStore::load(&config_dir, app.handle());
            setup::watch_installed_mods(&setup);
            let customize = customize::Customize {
                dir: app.path().app_local_data_dir()?.join(yestplay_host::customize::FOLDER),
                changed: Arc::default(),
            };
            let host = launch_host_supervisor(
                app.handle(),
                open_request.clone(),
                accounts.clone(),
                shared.clone(),
                setup.game(),
                CabLook { config_dir: config_dir.clone(), customize_changed: customize.changed.clone() },
            )?;
            app.manage(customize);
            app.manage(SettingsStore { file, shared });
            app.manage(setup);
            app.manage(std::sync::Mutex::new(host));
            spawn_update_check();
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build the YuTruck app");

    app.run(|app, event| {
        if let RunEvent::Exit = event {
            stop_host(app);
        }
    });
}

/// 頁面遲遲未報就緒（載入失敗）時，逾時後照樣顯示視窗，總好過什麼都沒有。
fn spawn_window_fallback(app: &tauri::App) {
    if let Some(window) = app.get_webview_window("main") {
        std::thread::spawn(move || {
            std::thread::sleep(WINDOW_FALLBACK_DELAY);
            if !window.is_visible().unwrap_or(true) {
                yestplay_host::startup::mark("app: window shown without its page ready");
                let _ = window.show();
            }
        });
    }
}

/// 停止主機，令其 WebView2 隨應用退出乾淨關閉。只停一次：已停的主機
/// 無事可停。`setup` 模組在移除資料前亦呼叫此函數，名稱不可改。
fn stop_host(app: &AppHandle) {
    if let Some(host) = app.try_state::<std::sync::Mutex<Host>>() {
        let mut host = host.lock().unwrap_or_else(|e| e.into_inner());
        host.stop_flag.store(true, Ordering::Relaxed);
        if let Some(supervisor) = host.supervisor.take() {
            let _ = supervisor.join();
        }
    }
}

// ── 主機監督 ────────────────────────────────────────────────────────────────

/// 主機決定螢幕外觀所需：設定所在目錄（駕駛室自行更換桌布時存檔用），
/// 以及玩家桌布與圖示集的變更計數。
struct CabLook {
    config_dir: PathBuf,
    customize_changed: Arc<std::sync::atomic::AtomicU64>,
}

/// 一次主機執行如何結束。
enum HostExit {
    /// 正常停止。
    Stopped,
    /// WebView2 瀏覽器程序在主機之下結束。
    BrowserGone,
    /// 需改用另一張 GPU 繪製駕駛室。
    GpuChanged,
    /// 其他失敗，附錯誤訊息。
    Failed(String),
}

/// 瀏覽器失敗後重啟主機的上限：時間窗內最多重啟次數、時間窗長度、每次間隔。
const MAX_RESTARTS: usize = 5;
const RESTART_WINDOW: Duration = Duration::from_secs(60);
const RESTART_DELAY: Duration = Duration::from_secs(1);
/// 改用另一張 GPU 前，等 WebView2 瀏覽器退出的最長時間。
const BROWSERS_GOING: Duration = Duration::from_secs(10);

/// 重啟預算：記錄時間窗內的重啟時刻，判斷還可否再重啟。
struct RestartBudget {
    stamps: Vec<Instant>,
}

impl RestartBudget {
    fn new() -> Self {
        Self { stamps: Vec::new() }
    }

    /// 記下一次重啟並回傳是否在預算之內：先剔除時間窗外的舊記錄，
    /// 再加入今次，總數不超過上限才准重啟。
    fn try_consume(&mut self, now: Instant) -> bool {
        self.stamps.retain(|&at| now.duration_since(at) < RESTART_WINDOW);
        self.stamps.push(now);
        self.stamps.len() <= MAX_RESTARTS
    }
}

/// 監督迴圈每輪重啟主機所需的全部共享輸入。
struct HostInputs {
    events: AppHandle,
    content: Content,
    data_dir: PathBuf,
    open_request: Arc<OpenRequest>,
    accounts: Arc<AccountRequests>,
    settings: Arc<SharedSettings>,
    game: Arc<SetUpGame>,
    map_builder: Option<PathBuf>,
    looks: CabLook,
    stop_flag: Arc<AtomicBool>,
}

/// 啟動主機監督執行緒：主機在自己的執行緒運行，瀏覽器程序意外結束時
/// 於新執行緒重啟，令駕駛室頁面回來而非一直空白；重啟有上限，
/// 反覆失敗則向介面回報而非無限重試。
fn launch_host_supervisor(
    app: &AppHandle,
    open_request: Arc<OpenRequest>,
    accounts: Arc<AccountRequests>,
    settings: Arc<SharedSettings>,
    game: Arc<SetUpGame>,
    looks: CabLook,
) -> Result<Host, Box<dyn std::error::Error>> {
    let content = resolve_cabin_content(app);
    let data_dir = app.path().app_local_data_dir()?;
    let map_builder = setup::map_builder_file(app);
    yestplay_host::log!(
        "maps: {}",
        map_builder
            .as_ref()
            .map_or("no map builder: built in YuTruck itself".into(), |file| format!("built by {}", file.display()))
    );
    let stop_flag = Arc::new(AtomicBool::new(false));
    let inputs = HostInputs {
        events: app.clone(),
        content,
        data_dir,
        open_request,
        accounts,
        settings,
        game,
        map_builder,
        looks,
        stop_flag: stop_flag.clone(),
    };
    let supervisor = std::thread::Builder::new()
        .name("yestplay-host-supervisor".into())
        .spawn(move || supervise_host(inputs))?;
    Ok(Host { stop_flag, supervisor: Some(supervisor) })
}

/// 監督迴圈：逐輪執行主機，依結束原因決定重啟、換 GPU 重啟或回報失敗。
fn supervise_host(inputs: HostInputs) {
    let mut budget = RestartBudget::new();
    loop {
        let exit = run_host_once(&inputs);
        let error = match exit {
            HostExit::Stopped => return,
            HostExit::BrowserGone | HostExit::GpuChanged if inputs.stop_flag.load(Ordering::Relaxed) => return,
            // 換 GPU 重啟不計入失敗預算；先等舊瀏覽器退出，否則新參數會被拒。
            HostExit::GpuChanged => {
                yestplay_host::wait_for_browsers(BROWSERS_GOING);
                continue;
            }
            HostExit::BrowserGone => {
                if budget.try_consume(Instant::now()) {
                    std::thread::sleep(RESTART_DELAY);
                    continue;
                }
                BrowserGone.to_string()
            }
            HostExit::Failed(error) => error,
        };
        report_host_failure(&inputs.events, &error);
        return;
    }
}

/// 向記錄與介面回報主機已停止（只顯示不記錄曾令玩家無從交代，故兩者都做）。
fn report_host_failure(events: &AppHandle, error: &str) {
    yestplay_host::log!("YuTruck engine stopped: {error}");
    let status = Status { error: Some(format!("YuTruck engine stopped: {error}")), ..Default::default() };
    let _ = events.emit("host-status", &status);
}

/// 在專屬執行緒執行一次主機，並把結果分類為 [`HostExit`]。
fn run_host_once(inputs: &HostInputs) -> HostExit {
    let (content, data_dir) = (inputs.content.clone(), inputs.data_dir.clone());
    let (open_request, settings, stop) =
        (inputs.open_request.clone(), inputs.settings.clone(), inputs.stop_flag.clone());
    let (accounts, game, map_builder) = (inputs.accounts.clone(), inputs.game.clone(), inputs.map_builder.clone());
    let status_events = inputs.events.clone();
    let (settings_events, settings_dir) = (inputs.events.clone(), inputs.looks.config_dir.clone());
    let customize_changed = inputs.looks.customize_changed.clone();
    let run = std::thread::Builder::new().name("yestplay-host".into()).spawn(move || {
        let config = Config {
            width: SCREEN_WIDTH,
            height: SCREEN_HEIGHT,
            content,
            data_dir,
            open_request,
            accounts,
            settings,
            game,
            map_builder,
            on_status: Box::new(move |status| {
                let _ = status_events.emit("host-status", status);
            }),
            // 駕駛室設定頁自行改了設定（桌布）：存檔並通知伴隨視窗。
            on_settings: Box::new(move |settings| {
                if let Err(error) = SettingsFile::in_dir(&settings_dir).save(settings) {
                    yestplay_host::log!("[settings] couldn't save the cab's change: {error}");
                }
                let _ = settings_events.emit("settings-changed", settings);
            }),
            customize_changed,
        };
        classify_host_result(yestplay_host::run(config, stop))
    });
    match run.map(|thread| thread.join()) {
        Ok(Ok(exit)) => exit,
        Ok(Err(_)) => HostExit::Failed("it crashed".into()),
        Err(e) => HostExit::Failed(e.to_string()),
    }
}

/// 把主機的回傳結果分類：瀏覽器消失與換 GPU 是可重啟的特殊情況。
fn classify_host_result(result: Result<(), yestplay_host::Error>) -> HostExit {
    match result {
        Ok(()) => HostExit::Stopped,
        Err(e) if e.is::<BrowserGone>() => HostExit::BrowserGone,
        Err(e) if e.is::<yestplay_host::graphics::GpuChanged>() => HostExit::GpuChanged,
        Err(e) => HostExit::Failed(e.to_string()),
    }
}

/// 駕駛室頁面來源：開發時用 Vite 開發伺服器，否則用打包的介面；
/// 未打包的正式建置則用原始碼旁的介面建置產物。
fn resolve_cabin_content(app: &AppHandle) -> Content {
    if cfg!(debug_assertions)
        && let Some(dev_url) = &app.config().build.dev_url
    {
        return Content::Url(format!("{}cabin.html", dev_url.as_str()));
    }
    let bundled =
        app.path().resource_dir().map(|dir| dir.join("ui")).ok().filter(|dir| dir.join("cabin.html").exists());
    let root = bundled.unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ui/dist"));
    Content::Folder { root, page: "cabin.html".into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 重啟預算時間窗內上限() {
        let now = Instant::now();
        let mut budget = RestartBudget::new();
        for _ in 0..MAX_RESTARTS {
            assert!(budget.try_consume(now));
        }
        assert!(!budget.try_consume(now));
    }

    #[test]
    fn 重啟預算舊記錄過期後恢復() {
        let now = Instant::now();
        let mut budget = RestartBudget::new();
        for _ in 0..MAX_RESTARTS {
            assert!(budget.try_consume(now));
        }
        assert!(budget.try_consume(now + RESTART_WINDOW + Duration::from_secs(1)));
    }

    #[test]
    fn 外部頁面地址固定() {
        // YuTruck 自家頁面與頻道定址前，地址一律留空，命令不開啟任何頁面。
        assert_eq!(SUPPORT_PAGE_URL, "");
        assert_eq!(Social::YouTube.url(), "");
        assert_eq!(Social::Discord.url(), "");
        assert_eq!(Social::Patreon.url(), "");
    }
}
