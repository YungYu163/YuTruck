//! 伴隨視窗的安裝設定（新手引導）後端：尋找遊戲（或由玩家指出位置）、
//! 檢查遊戲（版本、DLC、各檔案的地圖模組、可繪製的貨車螢幕），並把
//! YestPlay 裝進遊戲（插件，以及由玩家自己遊戲建出的遊戲模組）。其後
//! 地圖由主機依此處設定好的遊戲建置。安裝結果記於 `setup.json`：
//! 設定好的遊戲，以及引導是否已完成。
//!
//! 引導認得的錯誤以鍵名回傳，由介面譯成玩家語言（`notTheGame`、
//! `gameGone`、`noPlugin`、`noDocuments` 等）；其餘（系統本身的錯誤）
//! 原樣回傳。
//!
//! 此處不保存或外送任何資料：檔案與模組名稱只顯示給玩家、從不寫下
//! （Road to Heavy 模組更永不顯示：其授權檔名含有玩家金鑰）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde::Serialize;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use westplay_host::log;
use westplay_host::maps::SetUpGame;
use westplay_mapdata::files::GameFiles;
use westplay_setup::game::{self, FoundBy, Game, Kind};
use westplay_setup::plugin::{self, InstallError};
use westplay_setup::record::Record;
use westplay_setup::trucks::{self, Fit};
use westplay_setup::{cab_mark, dlc, game_mod, pick, places, profiles, tablet};

// ── 安裝記錄與共享狀態 ──────────────────────────────────────────────────────

/// 安裝結果與已設定好的遊戲，與主機共享（供地圖建置）。
pub struct SetupStore(Arc<SetupInner>);

struct SetupInner {
    /// 設定資料夾，安裝記錄存放於此。
    config_dir: PathBuf,
    record_lock: Mutex<Record>,
    game_handle: Arc<SetUpGame>,
    /// 待安裝的插件路徑；`None` 表示此建置未附插件。
    plugin_path: Option<PathBuf>,
}

impl SetupStore {
    /// 從 `dir` 載入安裝記錄，並把記錄中的遊戲交給主機。
    pub fn load(dir: &Path, app: &AppHandle) -> Self {
        let record = Record::load(dir);
        let game_handle = Arc::new(SetUpGame::new(record.dirs()));
        Self(Arc::new(SetupInner {
            config_dir: dir.to_path_buf(),
            record_lock: Mutex::new(record),
            game_handle,
            plugin_path: locate_plugin(app),
        }))
    }

    /// 已設定好的遊戲，供主機使用。
    pub fn game(&self) -> Arc<SetUpGame> {
        self.0.game_handle.clone()
    }
}

impl SetupInner {
    /// 目前安裝記錄的副本。
    fn snapshot_record(&self) -> Record {
        self.record_lock.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// 修改安裝記錄：套用變更、存檔、再把遊戲清單同步給主機。
    fn apply_record_change(&self, change: impl FnOnce(&mut Record)) -> Result<(), String> {
        let mut record = self.record_lock.lock().unwrap_or_else(|e| e.into_inner());
        change(&mut record);
        record.save(&self.config_dir).map_err(|e| format!("Couldn't save YestPlay's setup: {e}"))?;
        self.game_handle.set(record.dirs());
        Ok(())
    }
}

// ── 隨附檔案定位 ────────────────────────────────────────────────────────────

/// 應用程式資源目錄下的檔案（取不到資源目錄時為 `None`）。
fn resource_file(app: &AppHandle, name: &str) -> Option<PathBuf> {
    app.path().resource_dir().ok().map(|dir| dir.join(name))
}

/// 與執行檔同目錄的檔案（取不到執行檔位置時為 `None`）。
fn beside_executable(name: &str) -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join(name)))
}

/// 在候選路徑中取第一個實際存在的檔案。
fn first_existing(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    candidates.into_iter().find(|path| path.is_file())
}

/// 待安裝的插件：隨應用程式附帶（資源目錄，或未打包正式建置時與執行檔
/// 同目錄）；開發時則用開發迴圈建置並安裝的那份正式建置插件。
fn locate_plugin(app: &AppHandle) -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        let dev_build = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/release").join(plugin::FILE_NAME);
        return first_existing([dev_build]);
    }
    first_existing(resource_file(app, plugin::FILE_NAME).into_iter().chain(beside_executable(plugin::FILE_NAME)))
}

/// 地圖建置器：隨應用程式附帶（與執行檔同目錄——開發建置建好後亦在此——
/// 或資源目錄）；`None` 表示地圖在 YestPlay 本身程序內建置。
pub fn map_builder_file(app: &AppHandle) -> Option<PathBuf> {
    let name = westplay_setup::map_builder::FILE_NAME;
    first_existing(beside_executable(name).into_iter().chain(resource_file(app, name)))
}

// ── 介面資料結構 ────────────────────────────────────────────────────────────

/// 一個遊戲安裝，如伴隨視窗所顯示。欄位順序與序列化名稱不可改。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameInfo {
    /// 哪款遊戲：`ets2` 或 `ats`。
    kind: Kind,
    dir: PathBuf,
    /// 尋獲方式：`steam`、`installed`（其他商店或官方安裝程式）或 `chosen`。
    found_by: &'static str,
    version: Option<String>,
    /// 此版本是否已實測支援。
    tested: bool,
    dlcs: usize,
}

impl From<&Game> for GameInfo {
    fn from(game: &Game) -> Self {
        Self {
            kind: game.kind,
            dir: game.dir.clone(),
            found_by: match game.found_by {
                FoundBy::Steam => "steam",
                FoundBy::Installed => "installed",
                FoundBy::Chosen => "chosen",
            },
            version: game.version.map(|version| version.to_string()),
            tested: game.tested(),
            dlcs: game.dlcs.len(),
        }
    }
}

fn game_infos(games: &[Game]) -> Vec<GameInfo> {
    games.iter().map(GameInfo::from).collect()
}

/// 安裝設定的整體狀態。欄位順序與序列化名稱不可改。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupState {
    /// 引導已走完：伴隨視窗直接開啟自己的頁面。
    finished: bool,
    /// YestPlay 已設定好的遊戲（若有且仍存在）：優先 ETS2，否則任一已設定者。
    game: Option<GameInfo>,
    /// 所有已設定好且仍存在的遊戲。
    games: Vec<GameInfo>,
    /// 自插件與模組裝入後 YestPlay 已更新：待遊戲關閉後由伴隨視窗重裝
    /// （`install_into_game`）。開發建置永不為真（其插件由開發迴圈安裝）。
    updated: bool,
    /// 需要重裝新插件與模組的遊戲（見 [`Self::updated`]）。
    outdated: Vec<GameInfo>,
    /// 電腦上找到的兩款遊戲全部安裝，ETS2 在前。
    found: Vec<GameInfo>,
    /// 遊戲正在運行（安裝與地圖建置須待其關閉）。
    game_running: bool,
    /// 引導語言的遊戲語言代碼（如 `tr_tr`），若已知；否則跟隨 Windows。
    language: Option<String>,
}

#[tauri::command]
pub async fn setup_state(store: State<'_, SetupStore>) -> Result<SetupState, String> {
    let inner = store.0.clone();
    offload(move || {
        let record = inner.snapshot_record();
        let found: Vec<Game> = Kind::ALL.into_iter().flat_map(game::find).collect();
        let games = record.games();
        let game = record.game(Kind::Ets2).or_else(|| games.first().cloned());
        let outdated: Vec<GameInfo> = games
            .iter()
            .filter(|game| record.finished && needs_reinstall(record.version_of(game)))
            .map(GameInfo::from)
            .collect();
        Ok(SetupState {
            finished: record.finished,
            game: game.as_ref().map(GameInfo::from),
            games: game_infos(&games),
            updated: !outdated.is_empty(),
            outdated,
            found: game_infos(&found),
            game_running: game::running(),
            language: detect_onboarding_language(),
        })
    })
    .await
}

/// 引導使用遊戲語言，如駕駛室內一樣（文字與地圖地名皆然）：取兩款遊戲中
/// 最後寫入的 `config.cfg` 所設語言，或試用覆寫（`WESTPLAY_LANGUAGE`）。
/// 從未啟動過遊戲者兩者皆無，引導便跟隨 Windows。
fn detect_onboarding_language() -> Option<String> {
    let forced = std::env::var("WESTPLAY_LANGUAGE").ok().filter(|code| !code.is_empty());
    forced.or_else(|| {
        let newest_config = Kind::ALL
            .into_iter()
            .filter_map(|kind| places::game_documents(kind).map(|documents| documents.join("config.cfg")))
            .filter_map(|config| Some((std::fs::metadata(&config).ok()?.modified().ok()?, config)))
            .max_by_key(|(written, _)| *written)?
            .1;
        westplay_mapdata::locale::game_language(&std::fs::read_to_string(newest_config).ok()?)
    })
}

#[tauri::command]
pub fn game_running() -> bool {
    game::running()
}

/// 玩家要求重新準備所選地圖（以資料夾名指定；未指定即全部，地圖頁面）：
/// 主機逐一重新建置，失敗過的亦包括在內。
#[tauri::command]
pub fn prepare_maps_again(folders: Option<Vec<String>>, store: State<'_, SetupStore>) {
    store.0.game_handle.prepare_maps_again(folders);
}

/// 請玩家指出遊戲位置（Windows 資料夾選擇器，標題 `title` 以其語言顯示）：
/// 回傳該處的遊戲，取消時回 `None`，選錯位置回錯誤鍵 `notTheGame`。
#[tauri::command]
pub async fn choose_game_folder(window: WebviewWindow, title: String) -> Result<Option<GameInfo>, String> {
    let owner = window.hwnd().map(|hwnd| hwnd.0 as isize).unwrap_or(0);
    offload(move || {
        let Some(dir) = pick::folder(owner, &title) else { return Ok(None) };
        Game::recognise(&dir).map(|game| Some(GameInfo::from(&game))).ok_or_else(|| "notTheGame".to_owned())
    })
    .await
}

// ── 遊戲檢查 ────────────────────────────────────────────────────────────────

/// 檢查遊戲所得。欄位順序與序列化名稱不可改。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameCheck {
    game: GameInfo,
    /// 遊戲擁有的 DLC 數量（每個 Steam 應用計一，含塗裝與旗幟包）。
    dlcs: usize,
    /// 會改變地圖的 DLC（地圖擴充、附公司的拖車包）名稱。
    map_dlcs: Vec<String>,
    /// 玩家檔案，最近存檔者在前。
    profiles: Vec<ProfileCheck>,
    /// YestPlay 支援的貨車及玩家能否在每輛使用：`ready`、`notInGame`
    /// 或 `notYet`（遊戲內有，但尚未支援其螢幕）。
    trucks: Vec<TruckCheck>,
    /// 遊戲模組無法由這款遊戲建出的原因（若有，如尚未支援的遊戲版本）。
    mod_problem: Option<String>,
    /// 遊戲內插件狀態：`missing`、`current` 或 `different`（另一版本）。
    plugin: &'static str,
    /// 遊戲內其他佔用貨車螢幕的 CarPlay 應用（如 `ymnOne`），應予移除。
    other_apps: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TruckCheck {
    /// 貨車識別碼（如 `scania-smart-dash`），供介面顯示在地化名稱。
    id: &'static str,
    name: &'static str,
    fit: &'static str,
    /// 來自模組的貨車（缺失表示沒有檔案使用它），非遊戲本體。
    from_mod: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileCheck {
    name: String,
    /// 檔案資料夾：主機的地圖狀態以此識別。
    dir: String,
    /// 所玩地圖：`europe` 或獨立地圖模組的地圖。
    map: String,
    /// 改變其地圖的模組，以遊戲內名稱列出。
    map_mods: Vec<String>,
    /// 無法讀取的地圖模組數（格式不支援）：其道路不入地圖。
    unreadable: usize,
    /// 使用 HVT 地圖：YestPlay 不支援（不建地圖，亦不提及其名稱）。
    hvt_map: bool,
}

/// 遊戲內插件狀態標籤：與隨附插件相同為 `current`，有但不同為
/// `different`，沒有為 `missing`。
fn plugin_state_label(game: &Game, ours: Option<&Path>) -> &'static str {
    match ours.map(|ours| plugin::state(game, ours)) {
        Some(Ok(plugin::State::Current)) => "current",
        Some(Ok(plugin::State::Different)) => "different",
        _ if game.plugins_dir().join(plugin::FILE_NAME).is_file() => "different",
        _ => "missing",
    }
}

#[tauri::command]
pub async fn check_game(dir: PathBuf, store: State<'_, SetupStore>) -> Result<GameCheck, String> {
    let ours = store.0.plugin_path.clone();
    offload(move || {
        log!("setup: checking the game in {}", dir.display());
        let game = Game::recognise(&dir).ok_or("gameGone")?;
        let (all_profiles, installed) = match places::game_documents(game.kind) {
            Some(documents) => {
                let user = places::steam_user();
                let found = profiles::find(game.kind, &documents, user.as_deref(), Some(&game));
                (found, profiles::installed(&documents, Some(&game)))
            }
            None => (Vec::new(), Vec::new()),
        };
        // HVT 地圖相關模組一律隱去，不顯示名稱。
        let profiles = all_profiles
            .iter()
            .map(|profile| {
                let hvt_map = profile.plays_hvt_map();
                let map_mods: Vec<_> = profile.map_mods().filter(|m| !hvt_map && !m.is_hvt_map()).collect();
                ProfileCheck {
                    name: profile.name.clone(),
                    dir: profile.dir.to_string_lossy().into_owned(),
                    map: profile.map.clone(),
                    map_mods: map_mods.iter().map(|m| m.name.clone()).collect(),
                    unreadable: map_mods.iter().filter(|m| m.problem.is_some()).count(),
                    hvt_map,
                }
            })
            .collect();
        let files = GameFiles::install(&game.dir).map_err(|e| e.to_string())?;
        let (patched, mod_problem) = match game_mod::build(&files, &[], &cab_mark::Marks::default()) {
            Ok((_, built)) => (built.patched, None),
            Err(problem) => (Vec::new(), Some(problem.to_string())),
        };
        let trucks = trucks::fit(game.kind, &files, &patched, &all_profiles, &installed)
            .into_iter()
            .map(|(truck, fit)| TruckCheck {
                id: truck.id,
                name: truck.name,
                fit: match fit {
                    Fit::Ready => "ready",
                    Fit::NotInGame => "notInGame",
                    Fit::NotYet => "notYet",
                },
                from_mod: matches!(truck.source, trucks::Source::Mod(_)),
            })
            .collect();
        let dlcs = dlc::read(&game);
        let plugin = plugin_state_label(&game, ours.as_deref());
        log!("setup: the game checked");
        Ok(GameCheck {
            game: GameInfo::from(&game),
            dlcs: dlc::count(&dlcs),
            map_dlcs: dlcs.iter().filter(|dlc| dlc.map).map(|dlc| dlc.name.clone()).collect(),
            profiles,
            trucks,
            mod_problem,
            plugin,
            other_apps: plugin::other_apps(&game),
        })
    })
    .await
}

// ── 遊戲模組建置 ────────────────────────────────────────────────────────────

/// 為遊戲及其已安裝模組建置遊戲模組，並算出平板在哪些車輛不顯示的標記。
///
/// 每一步開始前先寫記錄：若某步令程式結束（模組讀取錯誤曾令伴隨視窗在
/// 按下安裝時關閉），最後一行記錄便指出當時讀到哪裡、讀著哪些模組。
fn assemble_game_mod(game: &Game) -> Result<(Vec<u8>, game_mod::Built, Vec<u64>), String> {
    log!("setup: the mod: reading the game's files");
    let files = GameFiles::install(&game.dir).map_err(|e| e.to_string())?;
    let mods = installed_mod_paths(game);
    let names: Vec<String> = mods
        .iter()
        .map(|path| path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into()))
        .collect();
    log!("setup: the mod: {} installed mods: {}", mods.len(), names.join(", "));
    log!("setup: the mod: the installed mods' trucks for the tablet");
    let (mod_trucks, apart) = tablet::mod_trucks_and_marks(&mods);
    log!("setup: the mod: the trucks' dashboard scripts ({} of the mods' trucks' slots)", mod_trucks.len());
    let marks = cab_mark::for_tablet(&files, &mods, &mod_trucks, &active_profile_mod_files(game));
    log!("setup: the mod: made");
    let (bytes, built) = game_mod::build(&files, &mod_trucks, &marks).map_err(|e| e.to_string())?;
    log!("setup: the mod: made, {} bytes", bytes.len());
    Ok((bytes, built, apart))
}

/// 各玩家檔案啟用中模組的檔案清單（逐檔案分組）：決定儀表板腳本實際
/// 載入的是哪一份，駕駛室標記須放進那一份。
fn active_profile_mod_files(game: &Game) -> Vec<Vec<PathBuf>> {
    let Some(documents) = places::game_documents(game.kind) else { return Vec::new() };
    let user = places::steam_user();
    profiles::active_mod_files(game.kind, &documents, user.as_deref(), Some(game))
}

/// 全部已安裝模組的檔案（不論是否在檔案中啟用），供平板貨車與
/// 模組車輛螢幕判定。
fn installed_mod_paths(game: &Game) -> Vec<PathBuf> {
    let documents = places::game_documents(game.kind);
    let installed = documents.map(|documents| profiles::installed_files(&documents, Some(game)));
    installed.unwrap_or_default().into_iter().map(|(files, _)| files).collect()
}

// ── 已安裝模組監看 ──────────────────────────────────────────────────────────

/// 檢查已安裝模組的間隔：看看有沒有平板尚未進駐的貨車或新的模組車輛螢幕。
const MODS_POLL_INTERVAL: Duration = Duration::from_secs(30);

/// 上次判定遊戲模組時所依據的狀態指紋：遊戲（資料夾、版本、DLC 數）、
/// 每個已安裝模組檔案（路徑、大小、最後修改時間），以及每個玩家檔案的
/// `profile.sii` 修改時間（其啟用模組決定標記放進哪份儀表板腳本）。
type ModsStamp =
    (PathBuf, Option<String>, usize, Vec<(PathBuf, u64, Option<SystemTime>)>, Vec<(PathBuf, Option<SystemTime>)>);

/// 持續令遊戲模組跟上已安裝模組的變化：平板進駐每輛有插槽的貨車
/// （遊戲本體與模組的皆然）、遊戲自身螢幕保持現況（新裝 DLC、遊戲更新），
/// 駕駛室標記在相關儀表板中。遊戲關閉期間一旦模組有變且模組未跟上，
/// 便重新建置（插件在遊戲啟動時掛載）。
pub fn watch_installed_mods(store: &SetupStore) {
    let inner = store.0.clone();
    let watch = move || {
        let mut settled = HashMap::new();
        loop {
            poll_all_games(&inner, &mut settled);
            std::thread::sleep(MODS_POLL_INTERVAL);
        }
    };
    if let Err(error) = std::thread::Builder::new().name("westplay-mods".into()).spawn(watch) {
        log!("setup: can't watch the installed mods for WestPlay's mod: {error}");
    }
}

/// 一輪檢查：逐一查看已設定好的遊戲；`settled` 記下每個遊戲資料夾
/// 上次判定無需再做事時的狀態指紋。
fn poll_all_games(inner: &SetupInner, settled: &mut HashMap<PathBuf, ModsStamp>) {
    let record = inner.snapshot_record();
    if !record.finished {
        return;
    }
    for game in record.games() {
        poll_one_game(&game, settled);
    }
}

/// 檔案的（路徑、大小、修改時間）指紋；讀不到中繼資料時大小作 0。
fn file_stamp(path: &Path) -> (PathBuf, u64, Option<SystemTime>) {
    let metadata = std::fs::metadata(path).ok();
    let size = metadata.as_ref().map_or(0, |metadata| metadata.len());
    (path.to_path_buf(), size, metadata.and_then(|metadata| metadata.modified().ok()))
}

/// 計算遊戲目前的狀態指紋（見 [`ModsStamp`]），連同已安裝模組清單一併回傳，
/// 免得判定需要重建時再找一次。
fn current_stamp(game: &Game) -> (Vec<PathBuf>, ModsStamp) {
    let mods = installed_mod_paths(game);
    let mut mod_stamps: Vec<_> = mods.iter().map(|files| file_stamp(files)).collect();
    mod_stamps.sort();
    let profile_stamps: Vec<(PathBuf, Option<SystemTime>)> = places::game_documents(game.kind)
        .map(|documents| {
            let user = places::steam_user();
            profiles::profile_files(game.kind, &documents, user.as_deref())
        })
        .unwrap_or_default()
        .into_iter()
        .map(|file| {
            let written = std::fs::metadata(&file).and_then(|metadata| metadata.modified()).ok();
            (file, written)
        })
        .collect();
    let stamp = (
        game.dir.clone(),
        game.version.map(|version| version.to_string()),
        game.dlcs.len(),
        mod_stamps,
        profile_stamps,
    );
    (mods, stamp)
}

/// 檢查單一遊戲的已安裝模組，必要時重新建置遊戲模組。
fn poll_one_game(game: &Game, settled: &mut HashMap<PathBuf, ModsStamp>) {
    let Some(ours) = places::westplay_documents().map(|dir| dir.join(game_mod::file_name(game.kind))) else { return };
    // 尚未設定好（安裝流程會建置），或遊戲正開著模組檔案。
    if !ours.is_file() || game::running() {
        return;
    }
    let (mods, stamp) = current_stamp(game);
    if settled.get(&game.dir) == Some(&stamp) {
        return;
    }
    let files = match GameFiles::install(&game.dir) {
        Ok(files) => files,
        Err(error) => return log!("setup: the installed mods: the game can't be read: {error}"),
    };
    let (mod_trucks, apart) = tablet::mod_trucks_and_marks(&mods);
    // 平板不顯示的車輛以目前模組狀態為準（插件在換車時讀取）。
    if let Some(dir) = ours.parent()
        && let Err(error) = tablet::write_apart(&apart, dir, game.kind)
    {
        log!("setup: the tablet's vehicles to keep it blank in not written: {error}");
    }
    let own = tablet::trucks(&files).unwrap_or_default();
    let wanted: Vec<tablet::Spot> = own
        .into_iter()
        .chain(mod_trucks.iter().cloned())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let present = tablet::trucks_in_mod(&ours);
    // 遊戲自身螢幕是否仍與遊戲現況一致（新裝 DLC、遊戲更新改了腳本）。
    let game_screens_current = game_mod::game_screens_current(&files, &ours);
    let marks = cab_mark::for_tablet(&files, &mods, &mod_trucks, &active_profile_mod_files(game));
    let marks_current = cab_mark::current(&marks, &ours);
    if wanted != present || !game_screens_current || !marks_current {
        if !game_screens_current {
            log!("setup: the game's screens in WestPlay's mod aren't as the game has them (a DLC since, an update)");
        }
        let rebuilt = rebuild_game_mod(&files, &mod_trucks, &marks, &ours, game.kind);
        let built = match rebuilt {
            Ok(built) => built,
            // 下一輪再試；不記指紋，免得誤以為已跟上。
            Err(error) => return log!("setup: WestPlay's mod not made again for the installed mods: {error}"),
        };
        log!(
            "setup: WestPlay's mod made again: the tablet at {} places (was {}), {} of them the mods' trucks'; the \
             cab's mark in {} dashboards",
            wanted.len(),
            present.len(),
            wanted.iter().filter(|spot| mod_trucks.contains(spot)).count(),
            built.cab_marks
        );
        for (script, why) in &marks.left {
            log!("setup: the cab's mark not in {script}: {why}");
        }
    }
    settled.insert(game.dir.clone(), stamp);
}

/// 重新建置遊戲模組並寫回原位置。
fn rebuild_game_mod(
    files: &GameFiles,
    mod_trucks: &[tablet::Spot],
    marks: &cab_mark::Marks,
    ours: &Path,
    kind: Kind,
) -> Result<game_mod::Built, String> {
    let (bytes, built) = game_mod::build(files, mod_trucks, marks).map_err(|error| error.to_string())?;
    let dir = ours.parent().ok_or("no folder")?;
    game_mod::install(&bytes, dir, kind).map_err(|error| error.to_string())?;
    Ok(built)
}

// ── 安裝 ────────────────────────────────────────────────────────────────────

/// 插件安裝結果。序列化形狀（`state` 標籤）不可改。
#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum PluginOutcome {
    Installed,
    /// 遊戲正在運行：須先關閉。
    InUse,
    /// 遊戲資料夾需要管理員權限：以 `administrator` 重試，由 Windows 詢問玩家。
    NeedsAdministrator,
    /// 玩家拒絕了 Windows 的詢問。
    Declined,
    Failed {
        error: String,
    },
}

/// 把插件安裝／移除的錯誤對應為介面結果。
fn outcome_of(result: Result<(), InstallError>) -> PluginOutcome {
    match result {
        Ok(()) => PluginOutcome::Installed,
        Err(InstallError::InUse) => PluginOutcome::InUse,
        Err(InstallError::NeedsAdministrator) => PluginOutcome::NeedsAdministrator,
        Err(InstallError::Declined) => PluginOutcome::Declined,
        Err(InstallError::Io(error)) => PluginOutcome::Failed { error: error.to_string() },
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallReport {
    plugin: PluginOutcome,
    /// 遊戲模組建置或寫入失敗的原因（若有）。
    mod_error: Option<String>,
    /// 全部就位：YestPlay 已在這款遊戲設定好（其後建置地圖）。
    done: bool,
}

/// 把 YestPlay 裝進 `dir` 的遊戲：先建置遊戲模組放進 YestPlay 自己的
/// 資料夾（由插件掛載進遊戲），再把插件放進遊戲的插件資料夾
/// （`administrator` 為真時經 Windows 詢問取得權限，只為那一次複製）。
/// 兩者皆就位才算設定完成並寫入記錄。
#[tauri::command]
pub async fn install_into_game(
    dir: PathBuf,
    administrator: bool,
    store: State<'_, SetupStore>,
) -> Result<InstallReport, String> {
    let inner = store.0.clone();
    offload(move || {
        log!("setup: installing into {}{}", dir.display(), if administrator { ", as administrator" } else { "" });
        let game = Game::recognise(&dir).ok_or("gameGone")?;
        let mod_error = install_game_mod(&game).err();
        log!("setup: the plugin into {}", game.plugins_dir().display());
        let plugin = match inner.plugin_path.as_deref() {
            None => PluginOutcome::Failed { error: "noPlugin".into() },
            Some(ours) => install_plugin_file(&game, ours, administrator),
        };
        let done = mod_error.is_none() && matches!(plugin, PluginOutcome::Installed);
        let mod_said = mod_error.as_deref().map_or_else(|| "in place".to_owned(), |error| format!("not in: {error}"));
        log!("setup: installed: the mod {mod_said}; the plugin {plugin:?}");
        if done {
            inner.apply_record_change(|record| record.set_up(&game, APP_VERSION))?;
        }
        Ok(InstallReport { plugin, mod_error, done })
    })
    .await
}

/// 建置並寫入遊戲模組；其後若遊戲曾由舊版設定，把舊模組副本從遊戲的
/// `mod` 資料夾與各檔案的啟用模組中移除（遊戲已關閉才安裝）。
/// 兩份副本會令遊戲在螢幕啟動時停下，插件亦不會在舊副本存在時掛載自己的。
fn install_game_mod(game: &Game) -> Result<(), String> {
    let (bytes, built, apart) = assemble_game_mod(game)?;
    if let Some(why) = &built.not_sharp {
        log!("setup: the 7\" Scania screen stays at the game's size: {why}");
    }
    let ours = places::westplay_documents().ok_or("noDocuments")?;
    log!("setup: the mod: written into {}", ours.display());
    game_mod::install(&bytes, &ours, game.kind).map_err(|e| format!("Couldn't write the mod: {e}"))?;
    tablet::write_apart(&apart, &ours, game.kind).map_err(|e| format!("Couldn't write the mod: {e}"))?;
    if let Some(documents) = places::game_documents(game.kind) {
        log!("setup: the mod: WestPlay 1.2's old copy taken out of the game's mods and profiles");
        westplay_setup::uninstall::remove_mod(&documents)
            .map_err(|e| format!("Couldn't take the old mod out of the game's mod folder: {e}"))?;
        let users = places::steam_users();
        let profiles = westplay_setup::uninstall::remove_from_profiles(game.kind, &documents, &users);
        for (file, error) in &profiles.failed {
            log!("setup: WestPlay's old mod left in {}: {error}", file.display());
        }
    }
    Ok(())
}

/// 安裝插件檔案；已是最新版本便直接視為完成。
fn install_plugin_file(game: &Game, ours: &Path, administrator: bool) -> PluginOutcome {
    if matches!(plugin::state(game, ours), Ok(plugin::State::Current)) {
        return PluginOutcome::Installed;
    }
    let installed = if administrator {
        plugin::install_as_administrator(game, ours)
    } else {
        plugin::install(game, ours).map(|_| ())
    };
    outcome_of(installed)
}

/// 本版 YestPlay 的版本號。
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 本版是否與當初裝入插件與模組的版本不同（`installed_by` 為空表示
/// 來自未記錄版本的舊版）。開發建置永不視為更新。
fn needs_reinstall(installed_by: Option<&str>) -> bool {
    !cfg!(debug_assertions) && installed_by != Some(APP_VERSION)
}

/// 引導已走完：寫入記錄。
#[tauri::command]
pub fn finish_setup(store: State<SetupStore>) -> Result<(), String> {
    store.0.apply_record_change(|record| record.finished = true)
}

/// 把阻塞工作（讀檔案、登錄檔、遊戲封存）移到非同步執行緒之外執行。
async fn offload<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| e.to_string())?
}

// ── 解除安裝 ────────────────────────────────────────────────────────────────

/// 把 YestPlay 從遊戲移除的結果，與伴隨視窗的 `UninstallReport` 對應。
/// 欄位順序與序列化名稱不可改。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallReport {
    plugin: PluginOutcome,
    mod_error: Option<String>,
    /// 已移除的玩家檔案數，以及無法移除（原樣保留）的數目。
    profiles_changed: usize,
    profiles_failed: usize,
    /// YestPlay 已離開遊戲（插件與模組皆除）：其後可移除自身資料。
    done: bool,
}

/// 把 YestPlay 從已設定好的遊戲移除（遊戲須已關閉）：先從各玩家檔案的
/// 啟用模組移除（逐一檢查、整檔寫回），再除螢幕模組，最後除插件
/// （`administrator` 為真時經 Windows 詢問，只為那一個檔案）。
/// 自身資料保留至 [`leave_pc`]。
#[tauri::command]
pub async fn uninstall_from_game(administrator: bool, store: State<'_, SetupStore>) -> Result<UninstallReport, String> {
    let inner = store.0.clone();
    offload(move || {
        if game::running() {
            return Err("gameRunning".into());
        }
        // 逐一處理已設定好的遊戲；一個也沒有（或已消失）時，照舊處理 ETS2 檔案。
        let set_up = inner.snapshot_record().games();
        let kinds: Vec<Kind> =
            if set_up.is_empty() { vec![Kind::Ets2] } else { set_up.iter().map(|game| game.kind).collect() };
        let users = places::steam_users();
        let (mut profiles_changed, mut profiles_failed, mut mod_error) = (0, 0, None);
        for kind in kinds {
            let documents = places::game_documents(kind).ok_or("noDocuments")?;
            let profiles = westplay_setup::uninstall::remove_from_profiles(kind, &documents, &users);
            profiles_changed += profiles.changed;
            profiles_failed += profiles.failed.len();
            let removed =
                westplay_setup::uninstall::remove_mod(&documents).and_then(|()| match places::westplay_documents() {
                    Some(ours) => westplay_setup::uninstall::remove_mod_from(&ours, kind),
                    None => Ok(()),
                });
            if let Err(error) = removed {
                mod_error.get_or_insert(error.to_string());
            }
        }
        // 未設定遊戲（或已消失）：無插件可除。多款遊戲時，以第一個除不掉的說明原因。
        let mut plugin = PluginOutcome::Installed;
        for game in &set_up {
            let removed =
                if administrator { plugin::uninstall_as_administrator(game) } else { plugin::uninstall(game) };
            let outcome = outcome_of(removed);
            if matches!(plugin, PluginOutcome::Installed) {
                plugin = outcome;
            }
        }
        let done = mod_error.is_none() && matches!(plugin, PluginOutcome::Installed);
        Ok(UninstallReport { plugin, mod_error, profiles_changed, profiles_failed, done })
    })
    .await
}

/// 伴隨視窗自身的瀏覽器資料（其 WebView2 設定檔）：YestPlay 結束前一直佔用。
const COMPANION_BROWSER_DIR: &str = "EBWebView";
/// 資料夾仍被佔用（瀏覽器未放開檔案）時重試移除的最長時間。
const REMOVE_RETRY_WINDOW: Duration = Duration::from_secs(20);

/// 伴隨視窗顯示移除進度期間，把 YestPlay 資料移離電腦（已離開遊戲後）：
/// 先停引擎（螢幕與各播放器瀏覽器隨之關閉、放開檔案），再除各播放器
/// 瀏覽器與全部登入狀態；除非 `keep`，地圖、玩家桌布與圖示集、設定
/// 一併移除；安裝記錄無論如何都移除（重裝時重新引導）。被剛關閉的
/// 瀏覽器仍佔用的逐一重試。留待 [`leave_pc`] 的：YestPlay 結束前佔用中
/// 的（伴隨視窗瀏覽器資料、記錄檔），以及此處仍除不掉的。
#[tauri::command]
pub async fn remove_data(keep: bool, app: AppHandle, store: State<'_, SetupStore>) -> Result<(), String> {
    let config = store.0.config_dir.clone();
    let data = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
    offload(move || {
        crate::stop_host(&app);
        let until = std::time::Instant::now() + REMOVE_RETRY_WINDOW;
        let kept = |path: &Path| {
            path.file_name().is_some_and(|name| {
                name == COMPANION_BROWSER_DIR || (keep && (name == "maps" || name == westplay_host::customize::FOLDER))
            })
        };
        let mut left = Vec::new();
        for path in std::fs::read_dir(&data).into_iter().flatten().flatten().map(|entry| entry.path()) {
            if !kept(&path) && !remove_with_retries(&path, until) {
                left.push(path);
            }
        }
        let settings = if keep { config.join(westplay_setup::record::FILE_NAME) } else { config };
        if !remove_with_retries(&settings, until) {
            left.push(settings);
        }
        if !left.is_empty() {
            let names: Vec<String> = left.iter().map(|path| path.display().to_string()).collect();
            log!("[uninstall] still in use, left for when WestPlay has ended: {}", names.join(", "));
        }
        Ok(())
    })
    .await
}

/// 移除檔案或資料夾；被佔用時重試至 `until` 為止，回傳是否已消失。
fn remove_with_retries(path: &Path, until: std::time::Instant) -> bool {
    loop {
        let removed = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
        match removed {
            Ok(()) => return true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) if std::time::Instant::now() >= until => return false,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(300)),
        }
    }
}

/// YestPlay 離開電腦（[`remove_data`] 之後）：啟動隱藏步驟等 YestPlay
/// 結束，移除此前佔用中的資料（伴隨視窗瀏覽器資料、文件夾內的記錄、
/// 除非 `keep` 的資料與設定資料夾本身、以及 [`remove_data`] 除不掉的），
/// 若曾安裝則靜默執行解除安裝程式把應用本身帶走。然後退出。
#[tauri::command]
pub fn leave_pc(keep: bool, app: AppHandle, store: State<SetupStore>) -> Result<(), String> {
    let config = store.0.config_dir.clone();
    let data = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
    let mut paths: Vec<PathBuf> = if keep {
        std::fs::read_dir(&data)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name().is_none_or(|name| name != "maps" && name != westplay_host::customize::FOLDER)
            })
            .chain([config.join(westplay_setup::record::FILE_NAME)])
            .collect()
    } else {
        vec![data, config]
    };
    if let Some(documents) = places::documents() {
        paths.push(documents.join("WestPlay"));
    }
    let uninstaller = beside_executable("uninstall.exe");
    spawn_after_exit_step(&paths, uninstaller.filter(|path| path.is_file()).as_deref())?;
    app.exit(0);
    Ok(())
}

// ── 結束後清理步驟（PowerShell）────────────────────────────────────────────

/// 啟動無視窗的隱藏步驟（PowerShell）：等本 YestPlay 程序結束（以程序
/// 消失為準，不猜時間），逐一移除 `paths`（被剛關閉瀏覽器佔用的重試），
/// 最後若有解除安裝程式便靜默執行。
fn spawn_after_exit_step(paths: &[PathBuf], uninstaller: Option<&Path>) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut script = build_after_exit_script(std::process::id(), paths);
    if let Some(uninstaller) = uninstaller {
        script.push_str(&format!("Start-Process -FilePath {} -ArgumentList '/S'\n", ps_quote(uninstaller)));
    }
    std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden"])
        .args(["-EncodedCommand", &ps_encoded_command(&script)])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Couldn't remove YestPlay's data: {e}"))
}

/// 隱藏步驟的腳本：等程序 `pid` 結束（最多一分鐘），再逐一移除 `paths`，
/// 被佔用時重試至多半分鐘。
fn build_after_exit_script(pid: u32, paths: &[PathBuf]) -> String {
    let list: Vec<String> = paths.iter().map(|path| ps_quote(path)).collect();
    [
        "$ErrorActionPreference = 'SilentlyContinue'".to_owned(),
        format!("$westplay = Get-Process -Id {pid}"),
        "if ($westplay) { $westplay.WaitForExit(60000) | Out-Null }".to_owned(),
        format!("foreach ($path in @({})) {{", list.join(", ")),
        "  for ($try = 0; $try -lt 60 -and (Test-Path -LiteralPath $path); $try++) {".to_owned(),
        "    Remove-Item -LiteralPath $path -Recurse -Force".to_owned(),
        "    if (Test-Path -LiteralPath $path) { Start-Sleep -Milliseconds 500 }".to_owned(),
        "  }".to_owned(),
        "}".to_owned(),
        String::new(),
    ]
    .join("\n")
}

/// 路徑的 PowerShell 字串寫法：單引號包覆，內含單引號加倍。
fn ps_quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "''"))
}

/// 腳本轉成 PowerShell `-EncodedCommand` 的格式：UTF-16 小端位元組的 base64。
fn ps_encoded_command(script: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for (i, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
            out.push(if i <= chunk.len() { char::from(ALPHABET[(n >> shift) as usize & 63]) } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 以其接受的編碼把腳本交給_powershell() {
        // "ab" 的 UTF-16 小端位元組為 61 00 62 00。
        assert_eq!(ps_encoded_command("ab"), "YQBiAA==");
        assert_eq!(ps_encoded_command("a"), "YQA=");
        assert_eq!(ps_encoded_command(""), "");
    }

    #[test]
    fn 隱藏步驟先等程式結束再逐一移除引號包覆的路徑() {
        let script = build_after_exit_script(4242, &[PathBuf::from(r"C:\Users\O'Brien\WestPlay")]);
        assert!(script.contains("Get-Process -Id 4242"));
        assert!(script.contains("WaitForExit"));
        assert!(script.contains(r"@('C:\Users\O''Brien\WestPlay')"));
    }

    #[test]
    fn 隱藏步驟無路徑時清單為空() {
        let script = build_after_exit_script(7, &[]);
        assert!(script.contains("foreach ($path in @()) {"));
        assert_eq!(ps_quote(Path::new(r"C:\plain\path")), r"'C:\plain\path'");
    }

    /// 真正的隱藏步驟：等一個仍在運行的程序（短暫 ping）結束後移除資料夾。
    #[test]
    #[ignore = "starts PowerShell"]
    fn 隱藏步驟在程序結束後移除資料夾() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let folder = std::env::temp_dir().join(format!("westplay-after-exit-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("inside")).unwrap();
        std::fs::write(folder.join("inside").join("file.txt"), "x").unwrap();
        let mut waiting = std::process::Command::new("ping")
            .args(["-n", "3", "127.0.0.1"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let started = std::time::Instant::now();
        let script = build_after_exit_script(waiting.id(), std::slice::from_ref(&folder));
        let status = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden"])
            .args(["-EncodedCommand", &ps_encoded_command(&script)])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .unwrap();
        let _ = waiting.wait();
        assert!(status.success());
        assert!(started.elapsed() >= std::time::Duration::from_millis(1500), "it didn't wait for the process");
        assert!(!folder.exists(), "the folder is still there");
    }
}
