//! 駕駛室地圖應用背後的地圖監看：為每個玩家檔案準備一張地圖，並把正在遊玩那張交給車機頁面。
//!
//! 地圖來源是伴隨程式選定的遊戲本體、其 DLC，以及該檔案啟用的地圖模組；遊玩中的檔案排在最前，
//! 其餘檔案按最近遊玩次序跟隨。來源完全相同的檔案共用同一份產物；某張地圖讀不懂或不獲允許，
//! 不會拖住其他地圖。尚無任何檔案的新玩家，先取得基礎遊戲地圖，也就是日後建立檔案時會玩到的那張
//! （除非之後加入地圖模組）。
//!
//! 建置只在遊戲關閉時進行，因為它需要數 GB 記憶體：遊戲運行期間排隊的地圖會等它關閉，車機則
//! 繼續顯示手上已有的版本（若有較舊的同圖建置）。可用記憶體不足 [`MEMORY_NEEDED`] 時同樣等待，
//! 待釋放後才開始；但若整台電腦的記憶體本來就少於門檻，則照樣建置，寧可慢一點並借用分頁檔，
//! 也不無限期等下去。不獲允許的地圖永不建置。
//!
//! 若裝有 TruckersMP，還會多出一張專屬地圖：所有檔案在該平台都玩同一張，檔案自身的模組不會載入，
//! 載入的是平台自己的封包。它的來源取自上一次 TruckersMP 會話實際掛載的封包；尚未有過會話時，
//! 則用平台現有的全部封包，排在遊玩中檔案的地圖之後立即準備。若上一次遊戲會話正是 TruckersMP，
//! 它就是正在遊玩的那張。發現平台便即時準備，不等第一次會話結束。
//!
//! 找出各檔案的地圖模組需要開啟封包，成本不低，因此只在相關條件改變時重做：換了遊玩檔案、
//! 某檔案的模組設定被改寫，或遊戲更新。建置失敗的地圖，也要等其來源改變後才再試。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use westplay_mapdata::export::{Progress, Stage, share};
use westplay_mapdata::{locale, save};
use westplay_setup::game::{Game, Kind};
use westplay_setup::{map, map_builder, places, profiles, truckersmp};

use crate::map_process;
use crate::settings::SharedSettings;

// ---------------------------------------------------------------------------
// 一、節奏與門檻常數（效能相關數值全部原樣保留）
// ---------------------------------------------------------------------------

/// 監看迴圈兩次查看之間的間隔：遊玩檔案是否改變、遊戲是否在運行，都按這個節奏確認。
const LOOK_INTERVAL: Duration = Duration::from_secs(10);

/// 建置進行期間，查看遊戲有否啟動的間隔；每次查看都要列舉系統程序，故不加密。
const GAME_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// 即使沒有任何檔案被改寫，也至少隔這麼久重新查看一次模組（例如 Workshop 模組在背景更新）。
const MOD_RECHECK_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// 建置開始前希望系統至少空出的記憶體（位元組）。門檻按基礎地圖的峰值加餘量定下；其後實測峰值更高，
/// 但調高會令 8 GB 記憶體的電腦一直等下去，故維持原值，超出空閒記憶體的部分由 Windows 以分頁檔補上。
pub const MEMORY_NEEDED: u64 = 3_500_000_000;

// 建置不會因佔用記憶體過多而被中止：最大的地圖模組需要超過任何合理份額，Windows 會借出磁碟空間。
// 「快速準備」模式也只在整台電腦用量低於五分之四時，才同時繪製更多區塊。

// ---------------------------------------------------------------------------
// 二、對外型別：狀態、伴隨程式清單、車機更新
// ---------------------------------------------------------------------------

/// 一張地圖目前的狀態，給伴隨程式視窗顯示。
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum MapStatus {
    /// 尚未查看。
    #[default]
    Unknown,
    /// 尚未在任何遊戲完成設定，或該遊戲已不存在。
    NoGame,
    Ready,
    /// 建置中：完成比例 0 至 1，連同目前階段。
    Building {
        done: f32,
        /// 目前正在做甚麼。
        stage: MapStage,
    },
    /// 待建置，等遊戲關閉；`stopped` 表示建置曾在進行中因遊戲啟動而被中止。
    WaitingForGame {
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        stopped: bool,
    },
    /// 待建置，等系統空出 `needed` 位元組記憶體（目前只有 `free`）。
    WaitingForMemory {
        needed: u64,
        free: u64,
    },
    /// 不獲允許的地圖。
    NotAllowed,
    Failed {
        error: String,
    },
    /// 屬於其他檔案的地圖，排在前面的地圖之後建置。
    Queued,
}

/// 伴隨程式檔案清單中的一行：檔案本身、其地圖狀態，以及建置時被略過的地圖模組。
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileMap {
    /// 所屬遊戲：`ets2` 或 `ats`。
    pub game: Kind,
    pub dir: String,
    /// 地圖輸出資料夾的名稱；共用地圖的檔案共用同一名稱，重新準備時亦以此指定。
    pub folder: String,
    pub status: MapStatus,
    /// 正在玩的地圖名稱。不獲允許的地圖及其模組一律不具名列出。
    pub map: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub map_mods: Vec<String>,
    #[serde(skip_serializing_if = "count_is_zero")]
    pub unreadable: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// 這行是 TruckersMP 的地圖（`dir` 為其安裝位置），而非某個檔案的。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truckersmp: bool,
    /// 這行是 TruckersMP 的 ProMods 伺服器地圖，與其一般伺服器地圖並列。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub promods: bool,
}

/// 建置中的地圖正處於哪個階段，供伴隨程式向玩家說明。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MapStage {
    /// 從遊戲、DLC 與地圖模組讀取扇區與定義。
    Reading,
    /// 把道路、路口、水體與陸地繪成形狀。
    Drawing,
    /// 把形狀切成圖磚。
    Tiles,
    /// 寫出其餘部分（路牌、地點、地圖清單）。
    Saving,
}

impl MapStage {
    /// 把建置器回報的進度階段，換成對外顯示的階段；圖磚階段的後段已屬寫出。
    fn from_progress(progress: &Progress) -> Self {
        match progress.stage {
            Stage::Reading => Self::Reading,
            Stage::Drawing => Self::Drawing,
            Stage::Tiles if progress.done < share::SAVING => Self::Tiles,
            Stage::Tiles | Stage::Done => Self::Saving,
        }
    }
}

/// 車機要顯示甚麼、伴隨程式要說甚麼，一次交齊。
#[derive(Clone, Debug, PartialEq)]
pub struct MapUpdate {
    /// 車機顯示的地圖資料夾名稱；`None` 表示沒有地圖可顯示。
    pub folder: Option<String>,
    /// 顯示中地圖的建置時間（1970 年起計秒數）；重建後資料夾不變，靠此分辨新舊。
    pub built: Option<u64>,
    /// 遊玩中檔案的地圖狀態。
    pub status: MapStatus,
    /// 每個檔案的地圖狀態。
    pub profiles: Vec<ProfileMap>,
}

// ---------------------------------------------------------------------------
// 三、設定共享狀態：已設定的遊戲與「重新準備」要求
// ---------------------------------------------------------------------------

/// 伴隨程式設定好的遊戲（每個遊戲一個資料夾），以及玩家要求重新準備地圖的次數與範圍。
/// 可從任何執行緒存取；任一有變，監看迴圈立即醒來查看，不等下一個節奏點。
#[derive(Debug, Default)]
pub struct SetUpGame {
    shared: Mutex<SetupSnapshot>,
    wakeup: Condvar,
}

/// [`SetUpGame`] 內部狀態的一份快照，可整份比較以判斷有否改變。
#[derive(Clone, Debug, Default, PartialEq)]
struct SetupSnapshot {
    game_dirs: Vec<PathBuf>,
    /// 玩家至今要求重新準備地圖的總次數。
    rebuild_requests: u64,
    /// 自監看迴圈上次查看以來累積的要求；查看時取走並清空。
    pending_rebuild: Option<RebuildScope>,
}

/// 玩家要求重新準備的範圍。
#[derive(Clone, Debug, PartialEq)]
enum RebuildScope {
    EveryMap,
    /// 指定資料夾名稱的那些地圖（即 `ProfileMap::folder`）。
    NamedFolders(std::collections::BTreeSet<String>),
}

impl RebuildScope {
    /// 兩次要求在監看迴圈查看前先後提出時，合併成一次：指定範圍取聯集，任一為全部即全部。
    fn merged_with(self, other: Self) -> Self {
        match (self, other) {
            (Self::NamedFolders(mut these), Self::NamedFolders(those)) => {
                these.extend(those);
                Self::NamedFolders(these)
            }
            _ => Self::EveryMap,
        }
    }

    /// 某地圖輸出資料夾是否落在要求範圍內。
    fn covers(&self, output_dir: &Path) -> bool {
        match self {
            Self::EveryMap => true,
            Self::NamedFolders(names) => {
                output_dir.file_name().is_some_and(|name| names.contains(&*name.to_string_lossy()))
            }
        }
    }
}

/// 鎖定一個 Mutex；即使先前有執行緒在持鎖時 panic（毒化），也取回內部值繼續用，
/// 因為這裡的狀態都是可安全沿用的普通資料。
fn lock_ignoring_poison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl SetUpGame {
    pub fn new(dirs: Vec<PathBuf>) -> Self {
        Self {
            shared: Mutex::new(SetupSnapshot { game_dirs: dirs, rebuild_requests: 0, pending_rebuild: None }),
            wakeup: Condvar::new(),
        }
    }

    fn lock_shared(&self) -> MutexGuard<'_, SetupSnapshot> {
        lock_ignoring_poison(&self.shared)
    }

    pub fn set(&self, dirs: Vec<PathBuf>) {
        self.lock_shared().game_dirs = dirs;
        self.wakeup.notify_all();
    }

    pub fn get(&self) -> Vec<PathBuf> {
        self.lock_shared().game_dirs.clone()
    }

    /// 要求重新準備指定資料夾名稱的地圖（`None` 為全部），失敗過的亦包括在內：
    /// 逐張重新建置（照舊只在遊戲關閉時），期間車機保留現有地圖。
    pub fn prepare_maps_again(&self, folders: Option<Vec<String>>) {
        let requested =
            folders.map_or(RebuildScope::EveryMap, |folders| RebuildScope::NamedFolders(folders.into_iter().collect()));
        let mut snapshot = self.lock_shared();
        snapshot.rebuild_requests += 1;
        snapshot.pending_rebuild = Some(match snapshot.pending_rebuild.take() {
            Some(earlier) => earlier.merged_with(requested),
            None => requested,
        });
        drop(snapshot);
        self.wakeup.notify_all();
    }

    /// 取走自上次查看以來累積的要求，取走後即忘記。
    fn take_pending_rebuild(&self) -> Option<RebuildScope> {
        self.lock_shared().pending_rebuild.take()
    }

    /// 最多等 `timeout`，直到狀態與 `known` 不同，或建置被叫停。
    fn wait_until_changed(&self, known: &SetupSnapshot, timeout: Duration, builds: &map_process::Builds) {
        let snapshot = self.lock_shared();
        let _ = self.wakeup.wait_timeout_while(snapshot, timeout, |snapshot| snapshot == known && !builds.stopped());
    }

    /// 喚醒所有正在等待的監看迴圈：其中一個要停止了。
    fn wake_waiters(&self) {
        let _held = self.lock_shared();
        self.wakeup.notify_all();
    }
}

// ---------------------------------------------------------------------------
// 四、監看句柄
// ---------------------------------------------------------------------------

/// 正在遊玩的遊戲與檔案（其地圖與地圖模組）：車機地圖的來源，路線的路口資料亦由此讀取。
/// 尚未推導出來、或沒有遊戲時為 `None`。
pub type PlayedMap = Arc<Mutex<Option<(Game, profiles::Profile)>>>;

pub struct MapWatch {
    pub updates: Receiver<MapUpdate>,
    /// 已推導出的遊玩中地圖。
    pub played: PlayedMap,
    /// 本監看的建置控制，隨句柄一同停止；執行緒亦隨之等待結束（見 [`Drop`]）。
    build_control: Arc<map_process::Builds>,
    setup: Arc<SetUpGame>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// 地圖是由外部建置器程序建置（可即時中止），還是就在本程序內建置。
    uses_builder_process: bool,
}

/// 監看隨句柄結束（主機運行結束：程式停止，或主機重新啟動）：正在跑的建置器被結束，
/// 下一輪監看要等這一輪完全消失後才開始，絕不與它並行建置同一資料夾。
/// 在本程序內進行的建置無法中止，則不等它，由它自行結束監看迴圈。
impl Drop for MapWatch {
    fn drop(&mut self) {
        self.build_control.stop();
        self.setup.wake_waiters();
        if let Some(worker) = self.worker.take()
            && self.uses_builder_process
        {
            let _ = worker.join();
        }
    }
}

impl MapWatch {
    /// 開始監看已設定遊戲（`game`）各檔案的地圖，需要時逐張建置到 `maps`，只在遊戲關閉時動手。
    /// 每張建置的努力程度在開始時從 `settings` 讀取；建置由建置器 `builder` 執行，
    /// 沒有建置器時則在本程序內進行。
    pub fn start(maps: PathBuf, game: Arc<SetUpGame>, settings: Arc<SharedSettings>, builder: Option<PathBuf>) -> Self {
        let (sender, updates) = mpsc::channel();
        let played = PlayedMap::default();
        let telling = played.clone();
        let build_control = Arc::new(map_process::Builds::default());
        let (watching, uses_builder_process) = (build_control.clone(), builder.is_some());
        let setup_for_worker = game.clone();
        let worker = std::thread::Builder::new()
            .name("westplay-maps".into())
            .spawn(move || {
                run_watch_loop(&maps, &setup_for_worker, &settings, builder.as_deref(), &sender, &telling, &watching)
            })
            .ok();
        Self { updates, played, build_control, setup: game, worker, uses_builder_process }
    }
}

// ---------------------------------------------------------------------------
// 五、推導依據與失敗帳本
// ---------------------------------------------------------------------------

/// TruckersMP 上次會話掛載封包的記錄檔名，放在地圖資料夾內：兩個遊戲各一份，
/// ProMods 伺服器的會話再分開一份，令兩張地圖在玩家往返兩類伺服器時各自保持原樣。
fn tmp_session_record_name(kind: Kind, promods: bool) -> &'static str {
    match (kind, promods) {
        (Kind::Ets2, false) => "truckersmp.json",
        (Kind::Ats, false) => "truckersmp-ats.json",
        (Kind::Ets2, true) => "truckersmp-promods.json",
        (Kind::Ats, true) => "truckersmp-ats-promods.json",
    }
}

/// TruckersMP 的安裝位置，連同其每個封包及各自的寫入時間。
type TmpInstallation = (PathBuf, Vec<(PathBuf, Option<SystemTime>)>);

/// 一個遊戲的地圖需求是從甚麼推導出來的：這裡任何一項不變，需求便沿用上次結果，不重新開啟封包。
#[derive(Clone, Debug, PartialEq)]
struct DerivationInputs {
    /// 遊戲資料夾（設定改指向另一個遊戲時改變）。
    game_dir: PathBuf,
    /// 遊戲日誌所指的已選檔案名稱，以及擁有最新存檔的檔案資料夾。
    selected_name: Option<String>,
    latest_save_profile: Option<PathBuf>,
    /// 每個檔案資料夾，連同其模組設定檔的最後寫入時間。
    profile_stamps: Vec<(PathBuf, Option<SystemTime>)>,
    executable_stamp: Option<SystemTime>,
    /// TruckersMP 安裝（若有）及其封包寫入時間；以及遊戲上次會話從它掛載的封包
    /// （`None` 表示上次會話不是 TruckersMP 的）。
    tmp_installation: Option<TmpInstallation>,
    tmp_session_packs: Option<Vec<PathBuf>>,
    /// 目前處於第幾個模組重查週期，令定期重查自然令依據「改變」。
    recheck_round: u64,
}

/// 建置失敗的地圖，按輸出資料夾記下當時的來源與失敗原因；來源不變便不再試，避免每隔數秒重蹈覆轍。
type FailureLedger = HashMap<PathBuf, (serde_json::Value, String)>;

/// 失敗帳本存放在地圖資料夾內的檔名。只存在記憶體的話，每次啟動都會把上次失敗
/// （例如建置器在其上崩潰）的地圖再花數分鐘、數 GB 重建一次，結果同樣失敗。
const FAILURE_LEDGER_FILE: &str = "failed.json";

/// 讀回先前存下的失敗帳本：以資料夾名稱為鍵，還原成完整路徑。讀不到或內容損壞時當作沒有記錄。
fn read_failure_ledger(maps: &Path) -> FailureLedger {
    let kept: HashMap<String, (serde_json::Value, String)> = std::fs::read(maps.join(FAILURE_LEDGER_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    kept.into_iter().map(|(folder, failure)| (maps.join(folder), failure)).collect()
}

/// 把失敗帳本寫回地圖資料夾；帳本為空時不留檔案。寫不進去會記一筆日誌，
/// 帳本本身仍保留在記憶體中，今次運行內照樣生效。
fn persist_failure_ledger(maps: &Path, ledger: &FailureLedger) {
    let path = maps.join(FAILURE_LEDGER_FILE);
    if ledger.is_empty() {
        let _ = std::fs::remove_file(&path);
        return;
    }
    let kept: BTreeMap<String, &(serde_json::Value, String)> = ledger
        .iter()
        .filter_map(|(folder, failure)| Some((folder.file_name()?.to_string_lossy().into_owned(), failure)))
        .collect();
    let written = serde_json::to_vec_pretty(&kept).map_err(std::io::Error::other).and_then(|json| {
        std::fs::create_dir_all(maps)?;
        std::fs::write(&path, json)
    });
    if let Err(error) = written {
        log!("maps: the maps that failed couldn't be kept in {}: {error}", path.display());
    }
}

/// 一個路徑的最後寫入時間，讀不到時為 `None`。
fn modified_at(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|metadata| metadata.modified()).ok()
}

/// 為一串路徑逐一配上寫入時間，次序不變。
fn stamp_paths(paths: impl IntoIterator<Item = PathBuf>) -> Vec<(PathBuf, Option<SystemTime>)> {
    paths.into_iter().map(|path| {
        let stamp = modified_at(&path);
        (path, stamp)
    }).collect()
}

// ---------------------------------------------------------------------------
// 六、監看主迴圈
// ---------------------------------------------------------------------------

/// 監看迴圈跨越每一輪查看保留的狀態：各遊戲的推導快取、失敗帳本、待重建清單等。
/// 全部只在監看執行緒內使用，不加鎖；快取命中時完全不重新開啟模組封包。
struct WatchState {
    /// 每個已設定遊戲在 Documents 內的資料夾，每個遊戲只找一次。
    documents_by_kind: HashMap<Kind, Option<PathBuf>>,
    /// 上次已送出的更新，相同時不重送。
    last_sent: Option<MapUpdate>,
    /// 每個遊戲上次推導出的需求，連同當時的依據（以遊戲資料夾為鍵）。
    derived_cache: HashMap<PathBuf, (DerivationInputs, Vec<MapRequirement>)>,
    /// 推導失敗（panic）的遊戲：當時依據與原因，依據不變便不再試。
    derivation_failures: HashMap<PathBuf, (DerivationInputs, String)>,
    ledger: FailureLedger,
    /// 玩家要求重新準備、尚未輪到的地圖（按輸出資料夾）。
    rebuild_queue: HashSet<PathBuf>,
    /// 已見過的重新準備要求總次數，用來察覺新要求。
    seen_rebuild_requests: u64,
    /// 無人再需要的地圖中，尚未整份移除、且已報告過一次的。
    removal_reported: HashSet<PathBuf>,
    /// 建置曾因遊戲啟動而中止、尚未重新建置的地圖。
    interrupted_by_game: HashSet<PathBuf>,
    left_out_cache: LeftOutCache,
}

impl WatchState {
    fn new(maps: &Path) -> Self {
        Self {
            documents_by_kind: HashMap::new(),
            last_sent: None,
            derived_cache: HashMap::new(),
            derivation_failures: HashMap::new(),
            ledger: read_failure_ledger(maps),
            rebuild_queue: HashSet::new(),
            seen_rebuild_requests: 0,
            removal_reported: HashSet::new(),
            interrupted_by_game: HashSet::new(),
            left_out_cache: LeftOutCache::default(),
        }
    }
}

/// 找出目前已設定的遊戲及其 Documents 資料夾：無法辨認的資料夾、找不到 Documents 的遊戲都略過。
/// Documents 位置按遊戲種類快取，每種只找一次。
fn discover_setup_games(
    game_dirs: &[PathBuf],
    documents_by_kind: &mut HashMap<Kind, Option<PathBuf>>,
) -> Vec<(Game, PathBuf)> {
    game_dirs
        .iter()
        .filter_map(|dir| Game::recognise(dir))
        .filter_map(|game| {
            let documents = documents_by_kind.entry(game.kind).or_insert_with(|| places::game_documents(game.kind));
            let documents = documents.clone()?;
            Some((game, documents))
        })
        .collect()
}

/// 已設定的遊戲排序：正在遊玩的排最前——運行中的優先，否則最近存檔的優先。
/// 用快取鍵排序，每個遊戲只查一次最新存檔；同鍵者保持原有次序。
fn order_games_by_recency(mut games: Vec<(Game, PathBuf)>, userdata: Option<&Path>) -> Vec<(Game, PathBuf)> {
    games.sort_by_cached_key(|(game, documents)| {
        let saved = save::latest(documents, userdata, game.kind.steam_app())
            .and_then(|save| std::fs::metadata(save).ok()?.modified().ok());
        (std::cmp::Reverse(game.kind.running()), std::cmp::Reverse(saved))
    });
    games
}

/// 把 TruckersMP 上次會話掛載的封包記下來，供其地圖日後使用。只在遊戲已關閉、日誌完整時記錄：
/// 遊戲啟動途中日誌只有已掛載的部分封包，會誤生另一張地圖，並令完整那張每次退出都被移除重建。
fn record_tmp_session(maps: &Path, game: &Game, inputs: &DerivationInputs) {
    let Some(session) = &inputs.tmp_session_packs else {
        return;
    };
    if game.kind.running() {
        return;
    }
    let promods = truckersmp::promods(session);
    if truckersmp::remember(&maps.join(tmp_session_record_name(game.kind, promods)), session) {
        let server = if promods { "a ProMods server" } else { "a server without ProMods" };
        log!("TruckersMP: its last session ({server}) mounted {} packs", session.len());
    }
}

fn run_watch_loop(
    maps: &Path,
    setup: &SetUpGame,
    settings: &SharedSettings,
    builder: Option<&Path>,
    sender: &Sender<MapUpdate>,
    played: &PlayedMap,
    builds: &map_process::Builds,
) {
    let mut state = WatchState::new(maps);
    while !builds.stopped() {
        // 目前登入的 Steam 帳戶（其雲端檔案亦屬遊戲所有），每輪重新確認。
        let userdata = places::steam_user();
        let snapshot = setup.lock_shared().clone();
        let discovered = discover_setup_games(&snapshot.game_dirs, &mut state.documents_by_kind);
        let games = order_games_by_recency(discovered, userdata.as_deref());

        // 玩家提出了新的重新準備要求：全部重新查看，要求範圍內的失敗記錄一併忘記。
        let mut requested_scope = None;
        if snapshot.rebuild_requests != state.seen_rebuild_requests {
            state.seen_rebuild_requests = snapshot.rebuild_requests;
            requested_scope = setup.take_pending_rebuild();
            state.derived_cache.clear();
            state.derivation_failures.clear();
            if let Some(scope) = &requested_scope {
                state.ledger.retain(|folder, _| !scope.covers(folder));
                persist_failure_ledger(maps, &state.ledger);
            }
        }

        // 所有遊戲的需求合成一張清單，遊玩中遊戲的排最前（其遊玩檔案的地圖就是車機顯示那張）；
        // 同時記下是否每個遊戲都推導成功，以及遊玩中遊戲失敗的原因。
        let mut requirements: Vec<MapRequirement> = Vec::new();
        let mut every_game_derived = true;
        let mut played_game_failure: Option<String> = None;
        for (index, (game, documents)) in games.iter().enumerate() {
            let inputs = capture_inputs(game, documents, userdata.as_deref());
            record_tmp_session(maps, game, &inputs);
            match derive_or_reuse(game, documents, userdata.as_deref(), inputs, maps, &mut state) {
                Ok(game_requirements) => requirements.extend(game_requirements),
                // 一個遊戲推導失敗，不妨礙其他遊戲的地圖照常準備。
                Err(error) => {
                    every_game_derived = false;
                    if index == 0 {
                        played_game_failure = Some(error);
                    }
                }
            }
        }
        // 已不再設定（或已消失）的遊戲的快取一併忘記。
        state.derived_cache.retain(|dir, _| games.iter().any(|(game, _)| &game.dir == dir));
        state.derivation_failures.retain(|dir, _| games.iter().any(|(game, _)| &game.dir == dir));

        let (update, built_one) = if games.is_empty() {
            *lock_ignoring_poison(played) = None;
            (MapUpdate { folder: None, built: None, status: MapStatus::NoGame, profiles: Vec::new() }, false)
        } else if let Some(error) = played_game_failure {
            // 遊玩中遊戲推導失敗：如實報告狀態（伴隨程式的地圖步驟與重新準備按鈕需要一個狀態顯示），
            // 車機保留現有地圖。
            let (folder, built) =
                state.last_sent.as_ref().map_or((None, None), |sent| (sent.folder.clone(), sent.built));
            (MapUpdate { folder, built, status: MapStatus::Failed { error }, profiles: Vec::new() }, false)
        } else {
            let (game, profile) = (&requirements[0].owner_game, &requirements[0].representative);
            let mut shared_played = lock_ignoring_poison(played);
            if shared_played.as_ref().is_none_or(|(known_game, known)| known_game != game || known != profile) {
                *shared_played = Some((game.clone(), profile.clone()));
            }
            drop(shared_played);

            if let Some(scope) = &requested_scope {
                state.rebuild_queue.extend(
                    requirements
                        .iter()
                        .filter(|requirement| requirement.permitted && scope.covers(&requirement.output_dir))
                        .map(|requirement| requirement.output_dir.clone()),
                );
            }
            let fast = settings.get().map.fast;
            let bookkeeping = BuildBookkeeping {
                ledger: &mut state.ledger,
                rebuild_queue: &mut state.rebuild_queue,
                interrupted_by_game: &mut state.interrupted_by_game,
                left_out_cache: &state.left_out_cache,
            };
            let (mut update, built_one) = advance_build_queue(
                &requirements,
                maps,
                fast,
                builder,
                bookkeeping,
                sender,
                &mut state.last_sent,
                builds,
            );
            // 有遊戲在運行卻未完成設定（例如手動放了插件進去）：其車機不顯示任何地圖，
            // 更不能顯示另一個遊戲的。
            if Kind::ALL.iter().any(|kind| kind.running() && !games.iter().any(|(game, _)| game.kind == *kind)) {
                update.folder = None;
                update.built = None;
            }
            (update, built_one)
        };

        if state.last_sent.as_ref() != Some(&update) {
            if sender.send(update.clone()).is_err() {
                return;
            }
            state.last_sent = Some(update);
        }

        // 無人再需要的地圖在此移除（兩輪查看之間沒有地圖在建置），且在狀態已報告之後：
        // 大地圖移除需時數分鐘，而在第一份狀態送出前，伴隨程式無狀態可顯示。
        // 只在每個遊戲的需求都已知時才移除，因為其他遊戲的地圖同樣有人需要。
        if !games.is_empty() && every_game_derived {
            prune_unwanted_maps(maps, &requirements, &mut state.removal_reported);
        }

        // 剛建好一張：立即看下一張，不等節奏點。
        if !built_one {
            setup.wait_until_changed(&snapshot, LOOK_INTERVAL, builds);
        }
    }
}

/// 一個遊戲的地圖需求：依據與上次相同便沿用快取，否則重新推導並存入快取；
/// 推導失敗（panic）的原因同樣按依據記下，依據不變便不再試。
fn derive_or_reuse(
    game: &Game,
    documents: &Path,
    userdata: Option<&Path>,
    inputs: DerivationInputs,
    maps: &Path,
    state: &mut WatchState,
) -> Result<Vec<MapRequirement>, String> {
    if let Some((known, requirements)) = state.derived_cache.get(&game.dir)
        && *known == inputs
    {
        return Ok(requirements.clone());
    }
    if let Some((known, error)) = state.derivation_failures.get(&game.dir)
        && *known == inputs
    {
        return Err(error.clone());
    }
    // 重新推導（逐個開啟每個檔案的地圖模組，檔案多時需時），並在日誌計時，
    // 令一輪永不結束的查看能看出停在哪裡。推導中的 panic（例如模組封包讀錯）
    // 只算這一輪失敗，不令整個監看永久停下。
    let started = Instant::now();
    log!("maps: working out each profile's map");
    let derived = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        derive_requirements(game, documents, userdata, &inputs, maps)
    }));
    match derived {
        Ok(requirements) => {
            log!(
                "maps: {} map(s) for the profiles, worked out in {:.1} s",
                requirements.len(),
                started.elapsed().as_secs_f32()
            );
            state.derivation_failures.remove(&game.dir);
            state.derived_cache.insert(game.dir.clone(), (inputs, requirements.clone()));
            Ok(requirements)
        }
        Err(panic) => {
            let error = format!("couldn't read the profiles' mods ({})", panic_message(&*panic));
            log!("maps: {error}");
            state.derived_cache.remove(&game.dir);
            state.derivation_failures.insert(game.dir.clone(), (inputs, error.clone()));
            Err(error)
        }
    }
}

/// 拍下一個遊戲此刻的推導依據。各項的求值次序與原來一致：先找最新存檔的檔案，
/// 再讀已選檔案、檔案清單與寫入時間、遊戲執行檔、TruckersMP 安裝與封包、會話日誌。
fn capture_inputs(game: &Game, documents: &Path, userdata: Option<&Path>) -> DerivationInputs {
    let latest_save_profile = save::latest(documents, userdata, game.kind.steam_app())
        .and_then(|save| save::profile_of(&save)?.parent().map(Path::to_path_buf));
    let selected_name = profiles::selected(documents);
    let profile_stamps = collect_profile_dirs(game.kind, documents, userdata)
        .into_iter()
        .map(|dir| {
            let stamp = modified_at(&dir.join("profile.sii"));
            (dir, stamp)
        })
        .collect();
    let executable_stamp = modified_at(&game.dir.join(game.kind.executable()));
    let tmp_installation = truckersmp::installation().map(|installation| {
        let packs = stamp_paths(truckersmp::packs(&installation, game.kind));
        (installation, packs)
    });
    let tmp_session_packs = std::fs::read(documents.join("game.log.txt"))
        .ok()
        .and_then(|log| truckersmp::mounted(&String::from_utf8_lossy(&log)));
    let recheck_round = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
        / MOD_RECHECK_INTERVAL.as_secs();
    DerivationInputs {
        game_dir: game.dir.clone(),
        selected_name,
        latest_save_profile,
        profile_stamps,
        executable_stamp,
        tmp_installation,
        tmp_session_packs,
        recheck_round,
    }
}

/// 某遊戲的全部檔案資料夾：Documents 內的兩處，加上目前 Steam 帳戶的雲端檔案，排序後回傳。
fn collect_profile_dirs(kind: Kind, documents: &Path, steam_user: Option<&Path>) -> Vec<PathBuf> {
    let mut folders = vec![documents.join("profiles"), documents.join("steam_profiles")];
    folders.extend(steam_user.map(|user| profiles::cloud_profiles(kind, user)));
    let mut dirs: Vec<PathBuf> = folders
        .iter()
        .flat_map(|folder| std::fs::read_dir(folder).into_iter().flatten().flatten())
        .map(|entry| entry.path())
        .filter(|dir| dir.join("profile.sii").is_file())
        .collect();
    dirs.sort();
    dirs
}

// ---------------------------------------------------------------------------
// 七、地圖需求的推導
// ---------------------------------------------------------------------------

/// 一張有檔案需要的地圖：所屬遊戲、輸出資料夾、來源指紋、代表檔案，以及共用它的全部檔案。
#[derive(Clone)]
struct MapRequirement {
    owner_game: Game,
    representative: profiles::Profile,
    member_dirs: Vec<PathBuf>,
    output_dir: PathBuf,
    source_fingerprint: serde_json::Value,
    language_code: Option<String>,
    permitted: bool,
    /// TruckersMP 的地圖，不是某個檔案的。
    is_tmp: bool,
    /// TruckersMP 的 ProMods 伺服器地圖。
    is_tmp_promods: bool,
}

/// 找出遊玩中檔案在清單中的位置：先按遊戲日誌所指的名稱（同名者以最新存檔那個優先），
/// 其次按最新存檔的資料夾，兩者都沒有時取清單第一個（最近建立的）。
fn played_profile_index(all: &[profiles::Profile], inputs: &DerivationInputs) -> Option<usize> {
    let named = inputs.selected_name.as_ref().and_then(|name| {
        let mut same: Vec<usize> = (0..all.len()).filter(|&index| &all[index].name == name).collect();
        same.sort_by_key(|&index| inputs.latest_save_profile.as_ref() != Some(&all[index].dir));
        same.first().copied()
    });
    match (named, &inputs.latest_save_profile) {
        (Some(index), _) => Some(index),
        (None, Some(dir)) => all.iter().position(|profile| &profile.dir == dir),
        (None, None) => (!all.is_empty()).then_some(0),
    }
}

/// 把檔案逐一併入需求清單：輸出資料夾相同（同一地圖、同一組地圖模組）的檔案共用一項，
/// 只把其資料夾加入成員名單；新地圖則以該檔案為代表建立一項。
fn merge_profile_requirements(
    requirements: &mut Vec<MapRequirement>,
    game: &Game,
    maps: &Path,
    language_code: &Option<String>,
    ordered_profiles: impl IntoIterator<Item = profiles::Profile>,
) {
    for profile in ordered_profiles {
        let output_dir = map::folder(maps, &profile);
        if let Some(existing) = requirements.iter_mut().find(|requirement| requirement.output_dir == output_dir) {
            existing.member_dirs.push(profile.dir.clone());
            continue;
        }
        requirements.push(MapRequirement {
            member_dirs: vec![profile.dir.clone()],
            owner_game: game.clone(),
            source_fingerprint: map::source(game, &profile, language_code.as_deref()),
            permitted: !profile.plays_hvt_map(),
            output_dir,
            representative: profile,
            language_code: language_code.clone(),
            is_tmp: false,
            is_tmp_promods: false,
        });
    }
}

/// TruckersMP 的需求（若已安裝）：一般伺服器一張，ProMods 伺服器在有過該類會話後再多一張；
/// 上次會話玩的那張排在最前，否則緊隨遊玩中檔案的地圖之後。
fn tmp_requirements(
    game: &Game,
    maps: &Path,
    language_code: &Option<String>,
    inputs: &DerivationInputs,
) -> Vec<MapRequirement> {
    let Some((installation, on_disk)) = &inputs.tmp_installation else {
        return Vec::new();
    };
    let last_session_promods = inputs.tmp_session_packs.as_deref().map(truckersmp::promods);
    let make = |packs: Vec<PathBuf>, promods: bool| {
        let profile = truckersmp::profile(game.kind, installation, &packs);
        MapRequirement {
            owner_game: game.clone(),
            member_dirs: vec![installation.clone()],
            source_fingerprint: map::source(game, &profile, language_code.as_deref()),
            output_dir: map::folder(maps, &profile),
            permitted: true,
            representative: profile,
            language_code: language_code.clone(),
            is_tmp: true,
            is_tmp_promods: promods,
        }
    };
    let others = truckersmp::remembered(&maps.join(tmp_session_record_name(game.kind, false)))
        .unwrap_or_else(|| on_disk.iter().map(|(pack, _)| pack.clone()).collect());
    let mut tmp = vec![make(others, false)];
    if let Some(packs) = truckersmp::remembered(&maps.join(tmp_session_record_name(game.kind, true))) {
        tmp.push(make(packs, true));
    }
    // 上次會話的那張排最前；同鍵者保持原有次序。
    tmp.sort_by_key(|requirement| Some(requirement.is_tmp_promods) != last_session_promods);
    tmp
}

/// 一個遊戲全部檔案需要的地圖：遊玩中檔案的排最前，其餘按最近遊玩次序；
/// 尚無任何檔案時，以新玩家將會建立的檔案代替。TruckersMP 的地圖按其規則插入。
fn derive_requirements(
    game: &Game,
    documents: &Path,
    userdata: Option<&Path>,
    inputs: &DerivationInputs,
    maps: &Path,
) -> Vec<MapRequirement> {
    let mut all = profiles::find(game.kind, documents, userdata, Some(game));
    let first = match played_profile_index(&all, inputs) {
        Some(index) => all.remove(index),
        None => profiles::Profile::new_player(game.kind),
    };
    let language_code =
        std::fs::read_to_string(documents.join("config.cfg")).ok().and_then(|c| locale::game_language(&c));

    let mut requirements: Vec<MapRequirement> = Vec::new();
    merge_profile_requirements(&mut requirements, game, maps, &language_code, std::iter::once(first).chain(all));

    let tmp = tmp_requirements(game, maps, &language_code, inputs);
    if !tmp.is_empty() {
        let at = if inputs.tmp_session_packs.is_some() { 0 } else { 1 }.min(requirements.len());
        requirements.splice(at..at, tmp);
    }
    requirements
}

// ---------------------------------------------------------------------------
// 八、無人需要的地圖清理
// ---------------------------------------------------------------------------

/// 地圖在被移除途中被改名時加上的後綴：一改名便不再算一張地圖，也看得出它正在離開。
const REMOVAL_SUFFIX: &str = ".removing";

/// 移除地圖資料夾內無人再需要的地圖：檔案被刪、模組組合改變，或昔日誤認的模組留下的產物。
/// 只碰自家命名的地圖資料夾；若需求中含有新玩家的空資料夾（即尚未找到任何檔案），
/// 則甚麼都不移除，免得檔案資料夾一時讀不到便把全部地圖當成無人需要。
/// 每張先改名加上 [`REMOVAL_SUFFIX`] 再刪除；Windows 可能一時鎖住其中檔案（例如防毒掃描），
/// 未能整份移除的會在每輪查看再試，並只報告一次（`reported`）。
fn prune_unwanted_maps(maps: &Path, requirements: &[MapRequirement], reported: &mut HashSet<PathBuf>) {
    if requirements.iter().any(|requirement| requirement.member_dirs.iter().any(|dir| dir.as_os_str().is_empty())) {
        return;
    }
    let wanted: HashSet<&Path> = requirements.iter().map(|requirement| requirement.output_dir.as_path()).collect();
    // 先把目錄清單整份讀完：Windows 在父目錄清單仍開啟時不許改名其中資料夾。
    let entries: Vec<(PathBuf, String)> = std::fs::read_dir(maps)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| (entry.path(), entry.file_name().to_string_lossy().into_owned()))
        .collect();
    for (mut folder, name) in entries {
        let already_leaving = name.strip_suffix(REMOVAL_SUFFIX).is_some_and(looks_like_map_folder_name);
        if !already_leaving {
            if wanted.contains(folder.as_path()) || !is_our_map_folder(&folder) {
                continue;
            }
            let renamed = maps.join(format!("{name}{}", REMOVAL_SUFFIX));
            if let Err(error) = std::fs::rename(&folder, &renamed) {
                if reported.insert(folder.clone()) {
                    log!("map {name}: no profile plays it any more; not removed yet (tried again): {error}");
                }
                continue;
            }
            folder = renamed;
            log!("map {name}: no profile plays it any more; removing it");
        }
        match delete_tree_tolerantly(&folder) {
            Ok(()) => log!("map {name}: removed, no profile plays it any more"),
            Err(error) => {
                if reported.insert(folder) {
                    log!("map {name}: no profile plays it any more; not removed whole yet (tried again): {error}");
                }
            }
        }
    }
}

/// 逐個檔案、逐個資料夾刪除整棵樹，刪不掉的先記下第一個錯誤、其餘照刪；
/// 全部刪完才刪目錄本身。一次過的遞迴刪除曾因單一檔案被佔用而中途停下，
/// 這種逐個刪除則能把舊地圖的萬多個圖磚整份清走。
fn delete_tree_tolerantly(dir: &Path) -> std::io::Result<()> {
    let entries: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)?.flatten().collect();
    let mut first_error = None;
    for entry in entries {
        let path = entry.path();
        let removed = if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            delete_tree_tolerantly(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(error) = removed {
            first_error.get_or_insert(error);
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => std::fs::remove_dir(dir),
    }
}

/// 資料夾名稱是否屬自家地圖命名格式：地圖名、連字號、16 位十六進位數字。
fn looks_like_map_folder_name(name: &str) -> bool {
    name.rsplit_once('-')
        .is_some_and(|(map, hash)| !map.is_empty() && hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit()))
}

/// 資料夾是否為自家地圖：名稱合格式，且內有地圖清單或圖磚資料夾（後者是先前移除到一半留下的）。
fn is_our_map_folder(folder: &Path) -> bool {
    let named = folder.file_name().and_then(|name| name.to_str()).is_some_and(looks_like_map_folder_name);
    let has_tiles = || {
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with("tiles-") && entry.path().is_dir())
    };
    named && (folder.join("map.json").is_file() || has_tiles())
}

// ---------------------------------------------------------------------------
// 九、靜止狀態與伴隨程式清單
// ---------------------------------------------------------------------------

/// 一張地圖在不建置時的狀態：不獲允許、失敗且來源未變、已建好，或待建置
///（包括玩家要求重新準備的）。判斷次序即優先次序。
fn resting_state(requirement: &MapRequirement, ledger: &FailureLedger, rebuild_queue: &HashSet<PathBuf>) -> MapStatus {
    if !requirement.permitted {
        return MapStatus::NotAllowed;
    }
    if rebuild_queue.contains(&requirement.output_dir) {
        return MapStatus::Queued;
    }
    if let Some((source, error)) = ledger.get(&requirement.output_dir)
        && map::same_source(source, &requirement.source_fingerprint)
    {
        return MapStatus::Failed { error: error.clone() };
    }
    if map::needs_building(&requirement.output_dir, &requirement.source_fingerprint) {
        MapStatus::Queued
    } else {
        MapStatus::Ready
    }
}

/// 每張已建地圖被略過的模組名單（讀自其清單），按輸出資料夾快取，清單寫入時間不變便沿用：
/// 建置進度的每一步都要為每張就緒地圖列出略過名單，逐次重讀清單純屬浪費。
#[derive(Default)]
struct LeftOutCache(std::cell::RefCell<HashMap<PathBuf, LeftOutCacheEntry>>);

/// 一筆快取：清單寫入時間，連同該次建置略過的模組名稱。
type LeftOutCacheEntry = (Option<u64>, Vec<String>);

impl LeftOutCache {
    fn names_for(&self, folder: &Path) -> Vec<String> {
        let built = manifest_built_at(folder);
        let mut known = self.0.borrow_mut();
        match known.get(folder) {
            Some((when, names)) if *when == built => names.clone(),
            _ => {
                let names: Vec<String> = map::left_out(folder).into_iter().map(|left| left.name).collect();
                known.insert(folder.to_owned(), (built, names.clone()));
                names
            }
        }
    }
}

/// 路徑的最後一段名稱（有損轉換）；沒有名稱時為 `None`。
fn path_file_name(path: &Path) -> Option<String> {
    path.file_name().map(|name| name.to_string_lossy().into_owned())
}

/// 每個檔案一行的伴隨程式清單：狀態、正在玩的地圖與地圖模組，全部按今次查看的檔案內容列出，
/// 令剛在遊戲內停用的模組立即從該行消失。不獲允許的地圖及其模組一律不具名。
fn companion_rows(
    requirements: &[MapRequirement],
    states: &[MapStatus],
    left_out_cache: &LeftOutCache,
) -> Vec<ProfileMap> {
    let mut rows = Vec::new();
    for (requirement, status) in requirements.iter().zip(states) {
        let left_out: Vec<String> = match status {
            MapStatus::Ready => left_out_cache.names_for(&requirement.output_dir),
            _ => Vec::new(),
        };
        let folder = path_file_name(&requirement.output_dir).unwrap_or_default();
        let hvt_map = requirement.representative.plays_hvt_map();
        let named_mods: Vec<&profiles::Mod> =
            requirement.representative.map_mods().filter(|m| !hvt_map && !m.is_hvt_map()).collect();
        let unreadable = named_mods.iter().filter(|m| m.problem.is_some()).count();
        let map_mods: Vec<String> = named_mods.iter().map(|m| m.name.clone()).collect();
        for dir in requirement.member_dirs.iter().filter(|dir| !dir.as_os_str().is_empty()) {
            rows.push(ProfileMap {
                game: requirement.owner_game.kind,
                dir: dir.to_string_lossy().into_owned(),
                folder: folder.clone(),
                status: status.clone(),
                map: requirement.representative.map.clone(),
                map_mods: map_mods.clone(),
                unreadable,
                left_out: left_out.clone(),
                truckersmp: requirement.is_tmp,
                promods: requirement.is_tmp_promods,
            });
        }
    }
    rows
}

/// serde 跳過序列化用的判斷：計數為零時不寫出該欄位。
fn count_is_zero(count: &usize) -> bool {
    *count == 0
}

// ---------------------------------------------------------------------------
// 十、建置佇列的推進
// ---------------------------------------------------------------------------

/// 監看迴圈在兩輪查看之間保留的建置簿記，推進佇列時借用。
struct BuildBookkeeping<'a> {
    /// 建置失敗的地圖與其來源（來源不變不再試）。
    ledger: &'a mut FailureLedger,
    /// 玩家要求重新準備的地圖。
    rebuild_queue: &'a mut HashSet<PathBuf>,
    /// 建置曾因遊戲啟動而中止、尚未重新建置的地圖。
    interrupted_by_game: &'a mut HashSet<PathBuf>,
    /// 每張已建地圖被略過的模組名單快取。
    left_out_cache: &'a LeftOutCache,
}

/// 按一組狀態組裝要送出的更新：遊玩檔案的地圖就緒便顯示它，不獲允許便不顯示，
/// 其餘情況顯示較舊的同圖建置（若有），狀態照實報告。
fn compose_update(
    requirements: &[MapRequirement],
    states: &[MapStatus],
    played_name: &Option<String>,
    older_folder: &Option<String>,
    played_built: Option<u64>,
    left_out_cache: &LeftOutCache,
) -> MapUpdate {
    let (folder, built) = match states[0] {
        MapStatus::Ready => (played_name.clone(), manifest_built_at(&requirements[0].output_dir)),
        MapStatus::NotAllowed => (None, None),
        _ => (older_folder.clone(), played_built),
    };
    MapUpdate {
        folder,
        built,
        status: states[0].clone(),
        profiles: companion_rows(requirements, states, left_out_cache),
    }
}

/// 建置進度是否值得記一筆日誌：換了階段，或在同一階段又推進了至少二十分之一。
fn progress_log_due(stage: Stage, last_stage: Option<Stage>, done: f32, last_done: f32) -> bool {
    Some(stage) != last_stage || done - last_done >= 0.05
}

/// 建置進度是否值得送給伴隨程式：換了對外階段，或在同一階段又推進了至少百分之一。
fn progress_send_due(stage: MapStage, last_stage: Option<MapStage>, done: f32, last_done: f32) -> bool {
    Some(stage) != last_stage || done - last_done >= 0.01
}

/// 一次建置的進度回報：按固定步幅記日誌與送出更新，避免每一步都驚動伴隨程式。
/// 日誌記下建的是甚麼、多大、佔多少記憶體，令過慢或過重的建置能看出卡在哪裡。
struct ProgressReporter<'a> {
    sender: &'a Sender<MapUpdate>,
    last_sent: &'a mut Option<MapUpdate>,
    requirements: &'a [MapRequirement],
    states_during: Vec<MapStatus>,
    building_index: usize,
    played_name: Option<String>,
    older_folder: Option<String>,
    played_built: Option<u64>,
    left_out_cache: &'a LeftOutCache,
    folder_label: String,
    started: Instant,
    last_logged_done: f32,
    last_logged_stage: Option<Stage>,
    last_sent_done: f32,
    last_sent_stage: Option<MapStage>,
}

impl ProgressReporter<'_> {
    /// 回報一步進度；`memory` 是建置本身佔用的記憶體（建置器程序或本程序的），由建置方告知。
    fn report(&mut self, progress: Progress, memory: Option<u64>) {
        if let Some(size) = progress.size {
            let [x0, z0, x1, z1] = size.extent;
            let folder = &self.folder_label;
            log!(
                "map {folder}: {} items, roads reaching {:.0} x {:.0} km, sea grid {:.0} million cells of {} m",
                size.items,
                (x1 - x0) / 1000.0,
                (z1 - z0) / 1000.0,
                size.sea_cells as f64 / 1e6,
                size.sea_cell
            );
        }
        if progress_log_due(progress.stage, self.last_logged_stage, progress.done, self.last_logged_done) {
            self.last_logged_done = progress.done;
            self.last_logged_stage = Some(progress.stage);
            let folder = &self.folder_label;
            log!(
                "map {folder}: {:?} {:.0}% at {:.0} s, YestPlay using {}",
                progress.stage,
                progress.done * 100.0,
                self.started.elapsed().as_secs_f32(),
                memory.map_or("?".into(), format_gibibytes)
            );
        }
        let stage = MapStage::from_progress(&progress);
        self.states_during[self.building_index] = MapStatus::Building { done: progress.done, stage };
        let update = compose_update(
            self.requirements,
            &self.states_during,
            &self.played_name,
            &self.older_folder,
            self.played_built,
            self.left_out_cache,
        );
        if progress_send_due(stage, self.last_sent_stage, progress.done, self.last_sent_done)
            && self.sender.send(update.clone()).is_ok()
        {
            self.last_sent_done = progress.done;
            self.last_sent_stage = Some(stage);
            *self.last_sent = Some(update);
        }
    }
}

/// 建置開始時記一筆：為哪個檔案建、模組清單、努力程度、由誰建置、系統空閒記憶體。
fn log_build_start(requirement: &MapRequirement, folder: &str, mods: &[&str], fast: bool, builder: Option<&Path>) {
    log!(
        "map {folder}: building for {:?} ({}, map mods {mods:?}){}, {}; {} free",
        requirement.representative.name,
        requirement.representative.map,
        if fast { ", faster: all but one thread, blocks at once up to four fifths of the memory" } else { "" },
        match (builder.is_some(), fast) {
            (true, true) => "in the map builder, mimalloc its allocator",
            (true, false) => "in the map builder",
            (false, _) => "in YestPlay itself (no map builder)",
        },
        physical_memory()
            .map_or("?".into(), |(free, total)| format!("{} of {}", format_gibibytes(free), format_gibibytes(total)))
    );
}

/// 顯示遊玩檔案已建好的地圖，並在遊戲關閉時建置下一張未建的（遊玩檔案的優先），
/// 否則等待。回傳要顯示與報告的更新，以及今次有否建好一張（有則立即看下一張）。
/// 建置途中遊戲啟動會令建置中止，留待遊戲關閉後再建；玩家會被告知先等地圖準備好才遊玩。
#[allow(clippy::too_many_arguments)]
fn advance_build_queue(
    requirements: &[MapRequirement],
    maps: &Path,
    fast: bool,
    builder: Option<&Path>,
    bookkeeping: BuildBookkeeping,
    sender: &Sender<MapUpdate>,
    last_sent: &mut Option<MapUpdate>,
    builds: &map_process::Builds,
) -> (MapUpdate, bool) {
    let BuildBookkeeping { ledger, rebuild_queue, interrupted_by_game, left_out_cache } = bookkeeping;
    let played = &requirements[0];
    let played_name = path_file_name(&played.output_dir);
    let played_built = manifest_built_at(&played.output_dir);
    // 遊玩檔案的地圖建好後顯示它；在此之前先顯示較舊的同圖建置（若有）。
    let older_folder = played_name.clone().filter(|_| played_built.is_some());
    let compose = |states: &[MapStatus]| {
        compose_update(requirements, states, &played_name, &older_folder, played_built, left_out_cache)
    };

    let mut states: Vec<MapStatus> =
        requirements.iter().map(|requirement| resting_state(requirement, ledger, rebuild_queue)).collect();
    let Some(next) = states.iter().position(|state| *state == MapStatus::Queued) else {
        return (compose(&states), false);
    };
    if westplay_setup::game::running() {
        states[next] =
            MapStatus::WaitingForGame { stopped: interrupted_by_game.contains(&requirements[next].output_dir) };
        return (compose(&states), false);
    }
    if let Some(free) = memory_shortfall(physical_memory()) {
        states[next] = MapStatus::WaitingForMemory { needed: MEMORY_NEEDED, free };
        return (compose(&states), false);
    }

    let requirement = &requirements[next];
    let states_during = states.clone();
    let folder_label = path_file_name(&requirement.output_dir).unwrap_or_default();
    let mods: Vec<&str> = requirement.representative.map_mods().map(|m| m.package.as_str()).collect();
    let started = Instant::now();
    log_build_start(requirement, &folder_label, &mods, fast, builder);

    let ended = {
        let mut reporter = ProgressReporter {
            sender,
            last_sent,
            requirements,
            states_during,
            building_index: next,
            played_name: played_name.clone(),
            older_folder: older_folder.clone(),
            played_built,
            left_out_cache,
            folder_label: folder_label.clone(),
            started,
            last_logged_done: -1.0,
            last_logged_stage: None,
            last_sent_done: -1.0,
            last_sent_stage: None,
        };
        reporter.report(Progress { stage: Stage::Reading, done: 0.0, size: None }, None);
        let request = map_builder::Request {
            game: requirement.owner_game.clone(),
            profile: requirement.representative.clone(),
            language: requirement.language_code.clone(),
            maps: maps.to_owned(),
            fast,
        };
        interrupted_by_game.remove(&requirement.output_dir);
        // 不屬於任何建置的中止訊號（上次建置結束後才提出的）不是今次的。
        builds.take_interrupted();
        // 建置失敗（模組讀錯、panic、建置器崩潰）只算這張地圖失敗，其他地圖照常準備。
        // 旁邊另有一條執行緒每隔數秒查看遊戲有否啟動，有則中止建置。
        let finished = AtomicBool::new(false);
        let ended = std::thread::scope(|scope| {
            scope.spawn(|| interrupt_build_if_game_starts(&finished, builds, &westplay_setup::game::running));
            let ended = map_process::build(builder, &request, builds, &mut |said| {
                if let map_builder::Said::Progress { stage, done, size, memory } = said
                    && let Some(progress) = map_builder::progress_of(&stage, done, size)
                {
                    reporter.report(progress, memory);
                }
            });
            finished.store(true, Ordering::Release);
            ended
        });
        ended
    };

    // 監看本身被叫停：不記失敗，下一輪監看會重新建置。
    if builds.stopped() {
        return (compose(&states), false);
    }
    // 因遊戲啟動而中止：等遊戲關閉後從頭再建。恰好在遊戲啟動時建完的則保留，
    // 因為已無可中止之物。
    if builds.take_interrupted() && !matches!(ended, map_builder::Said::Built(_)) {
        let folder = &folder_label;
        log!(
            "map {folder}: stopped at {:.0} s, the game started; prepared again once it's closed",
            started.elapsed().as_secs_f32()
        );
        interrupted_by_game.insert(requirement.output_dir.clone());
        states[next] = MapStatus::WaitingForGame { stopped: true };
        return (compose(&states), false);
    }

    match ended {
        map_builder::Said::Built(outcome) => {
            for left in &outcome.left_out {
                log!(
                    "map {}: built without {}, which couldn't be read: {}",
                    requirement.output_dir.display(),
                    left.name,
                    left.error
                );
            }
            if let Some(error) = &outcome.time_zones_unread {
                log!(
                    "map {}: built without time zones (the cab's clock the game's time): {error}",
                    requirement.output_dir.display()
                );
            }
            let (unread, first) = &outcome.unread;
            if *unread > 0 {
                log!(
                    "map {}: {unread} files couldn't be read or clash, so what they define is left out or replaced \
                     (the first {}): {}",
                    requirement.output_dir.display(),
                    first.len(),
                    first.join("; ")
                );
            }
            match outcome.not_owned {
                Some((guarded, elsewhere)) => log!(
                    "map {}: only what the game has: {guarded} items of map DLCs it hasn't and {elsewhere} in states it hasn't left out",
                    requirement.output_dir.display()
                ),
                None if requirement.owner_game.kind == Kind::Ats => log!(
                    "map {}: drawn whole: the game's list of its map DLCs wasn't found in its executable",
                    requirement.output_dir.display()
                ),
                None => {}
            }
            if let Some((fit, used)) = outcome.world {
                log!(
                    "map {}: the game's world picture fits {:.1}% of its roads ({})",
                    requirement.output_dir.display(),
                    100.0 * fit,
                    if used { "used for its sea and beyond" } else { "not used: sea by the roads alone" }
                );
            }
            if map::needs_building(&requirement.output_dir, &requirement.source_fingerprint) {
                // 建好了，卻不是所要求的那張（來源在建置期間改變了）：不立即重建，
                // 當作失敗記下，待來源再變時才試。
                let error = "the map built isn't the one asked for".to_owned();
                ledger.insert(requirement.output_dir.clone(), (requirement.source_fingerprint.clone(), error.clone()));
                persist_failure_ledger(maps, ledger);
                states[next] = MapStatus::Failed { error };
            } else {
                // 建好了：先前留下的失敗記錄不再適用。
                if ledger.remove(&requirement.output_dir).is_some() {
                    persist_failure_ledger(maps, ledger);
                }
                states[next] = MapStatus::Ready;
            }
        }
        // 遊戲在建置開始前已啟動（建置方自己的檢查）：等它關閉，重新準備要求保留。
        map_builder::Said::Failed(map_builder::Failure::GameRunning) => {
            states[next] = MapStatus::WaitingForGame { stopped: false };
            return (compose(&states), false);
        }
        map_builder::Said::Failed(map_builder::Failure::Error { error }) => {
            log!("map {}: {error}", requirement.output_dir.display());
            ledger.insert(requirement.output_dir.clone(), (requirement.source_fingerprint.clone(), error.clone()));
            persist_failure_ledger(maps, ledger);
            states[next] = MapStatus::Failed { error };
        }
        map_builder::Said::Progress { .. } => unreachable!("a build ends built or failed"),
    }

    // 重新準備要求已完成（失敗的話已記入帳本）。
    rebuild_queue.remove(&requirement.output_dir);
    // 分層載入：建置帶模組的地圖時，已先建好（或確認就緒）共用的基礎層，
    // 因此同一輪被要求重新準備的同地圖原版檔案其實已經就緒，其要求一併視為完成，
    // 不再從 0% 建第二次。
    for other in requirements {
        if base_layer_satisfied_by(requirement, other) {
            rebuild_queue.remove(&other.output_dir);
        }
    }
    (compose(&states), true)
}

/// `other` 的地圖是否就是 `built` 建置時確保就緒的共用基礎層：同一地圖、`built` 帶地圖模組、
/// `other` 不帶，且 `other` 的地圖已按目前來源建好。
fn base_layer_satisfied_by(built: &MapRequirement, other: &MapRequirement) -> bool {
    built.representative.map_mods().next().is_some()
        && other.representative.map == built.representative.map
        && other.representative.map_mods().next().is_none()
        && !map::needs_building(&other.output_dir, &other.source_fingerprint)
}

/// 建置進行期間每隔 [`GAME_POLL_INTERVAL`] 查看遊戲有否啟動（由 `running` 判斷），
/// 直至建置完成（`finished`）；遊戲一旦啟動便中止建置。回傳有否中止。
fn interrupt_build_if_game_starts(
    finished: &AtomicBool,
    builds: &map_process::Builds,
    running: &(dyn Fn() -> bool + Sync),
) -> bool {
    /// 兩次查看遊戲之間，查看建置有否完成的間隔。
    const COMPLETION_POLL_INTERVAL: Duration = Duration::from_millis(100);
    let mut next_look = Instant::now();
    while !finished.load(Ordering::Acquire) {
        if Instant::now() >= next_look {
            if running() {
                builds.interrupt();
                return true;
            }
            next_look = Instant::now() + GAME_POLL_INTERVAL;
        }
        std::thread::sleep(COMPLETION_POLL_INTERVAL);
    }
    false
}

// ---------------------------------------------------------------------------
// 十一、系統記憶體與雜項工具
// ---------------------------------------------------------------------------

/// panic 帶出的訊息（若它以文字形式給出）。
pub(crate) fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|text| text.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "an error YestPlay didn't expect".into())
}

/// 本程序佔用的記憶體（私有位元組，不論在 RAM 還是已換出到分頁檔都計算在內）。
pub(crate) fn process_memory() -> Option<u64> {
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut counters =
        PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    // SAFETY: `counters` 是本地變數且已設定其大小，按大小所指的較大形式讀取。
    unsafe {
        GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(), counters.cb)
    }
    .ok()?;
    Some(counters.PrivateUsage as u64)
}

/// 位元組數以 GiB 表示，保留一位小數，供日誌閱讀。
fn format_gibibytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
}

/// 向 Windows 查詢記憶體狀態的快照；查詢失敗時為 `None`。
fn memory_status_snapshot() -> Option<windows::Win32::System::SystemInformation::MEMORYSTATUSEX> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `status` 是本地變數且已設定其大小，符合呼叫要求。
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status)
}

/// 電腦記憶體總量（位元組）。
pub(crate) fn total_memory() -> Option<u64> {
    physical_memory().map(|(_, total)| total)
}

/// 電腦記憶體：目前空閒量與總量（位元組）；Windows 不告知時為 `None`。
fn physical_memory() -> Option<(u64, u64)> {
    let status = memory_status_snapshot()?;
    Some((status.ullAvailPhys, status.ullTotalPhys))
}

/// 目前真正可用的記憶體（位元組）：空閒實體記憶體與 Windows 還能借出的額度兩者取小，
/// 超出後者的配置會失敗，不論空閒多少。
pub(crate) fn free_memory() -> Option<u64> {
    let status = memory_status_snapshot()?;
    Some(status.ullAvailPhys.min(status.ullAvailPageFile))
}

/// 建置需要等待更多記憶體時，回傳目前空閒量：電腦總量足夠、只是此刻不夠空閒。
/// 總量本來就不足的電腦不等（等了也不會來），直接建置，慢一點而已。
fn memory_shortfall(memory: Option<(u64, u64)>) -> Option<u64> {
    let (free, total) = memory?;
    (total >= MEMORY_NEEDED && free < MEMORY_NEEDED).then_some(free)
}

/// 地圖資料夾內清單的寫入時間（即建置完成時間，1970 年起計秒數），未建置時為 `None`。
fn manifest_built_at(folder: &Path) -> Option<u64> {
    let written = std::fs::metadata(folder.join("map.json")).and_then(|m| m.modified()).ok()?;
    written.duration_since(SystemTime::UNIX_EPOCH).ok().map(|since| since.as_secs())
}

/// 通知車機顯示哪張地圖的訊息：地圖資料夾名稱與建置時間，沒有地圖時兩者皆為 `null`。
pub fn map_message(folder: Option<&str>, built: Option<u64>) -> String {
    serde_json::json!({ "type": "map", "folder": folder, "built": built }).to_string()
}

// ---------------------------------------------------------------------------
// 十二、測試
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_caught_says_what_it_said() {
        let caught = |run: fn()| panic_message(&*std::panic::catch_unwind(run).unwrap_err());
        // 玩家實際遇過的（2.0.3）：一個 clamp 自己的格式化訊息。
        assert_eq!(
            caught(|| panic!("min > max. min = {}, max = {}", 65536, 42304)),
            "min > max. min = 65536, max = 42304"
        );
        assert_eq!(caught(|| panic!("a plain message")), "a plain message");
        assert_eq!(caught(|| std::panic::panic_any(7)), "an error YestPlay didn't expect");
    }

    #[test]
    fn tells_the_cab_its_maps_folder() {
        assert_eq!(map_message(Some("europe-1"), Some(7)), r#"{"built":7,"folder":"europe-1","type":"map"}"#);
        assert_eq!(map_message(None, None), r#"{"built":null,"folder":null,"type":"map"}"#);
    }

    #[test]
    fn logs_the_memory_a_build_takes() {
        // 本程序自己的佔用：大於零，且少於電腦總量。
        let taken = process_memory().unwrap();
        assert!(taken > 0 && taken < physical_memory().unwrap().1, "{taken}");
        assert_eq!(format_gibibytes(6 * (1 << 30) + (1 << 29)), "6.5 GB");
    }

    #[test]
    fn looks_at_once_when_setup_sets_the_game() {
        let setup = Arc::new(SetUpGame::default());
        let setter = setup.clone();
        let started = Instant::now();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            setter.set(vec![PathBuf::from("game")]);
        });
        setup.wait_until_changed(&SetupSnapshot::default(), Duration::from_secs(10), &map_process::Builds::default());
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(setup.get(), [PathBuf::from("game")]);
        thread.join().unwrap();
    }

    #[test]
    fn looks_at_once_when_the_player_asks_to_prepare_the_maps_again() {
        let setup = Arc::new(SetUpGame::new(vec![PathBuf::from("game")]));
        let known = setup.lock_shared().clone();
        let asker = setup.clone();
        let started = Instant::now();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            asker.prepare_maps_again(None);
        });
        setup.wait_until_changed(&known, Duration::from_secs(10), &map_process::Builds::default());
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(setup.lock_shared().rebuild_requests, 1);
        thread.join().unwrap();
    }

    /// 在兩輪查看之間等待的監看，被叫停時立即醒來，令下一輪監看永不與它並行。
    #[test]
    fn a_watch_waiting_stops_at_once() {
        let setup = Arc::new(SetUpGame::new(vec![PathBuf::from("game")]));
        let known = setup.lock_shared().clone();
        let builds = Arc::new(map_process::Builds::default());
        let (waker, stopper) = (setup.clone(), builds.clone());
        let started = Instant::now();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            stopper.stop();
            waker.wake_waiters();
        });
        setup.wait_until_changed(&known, Duration::from_secs(10), &builds);
        assert!(started.elapsed() < Duration::from_secs(5));
        thread.join().unwrap();
    }

    /// 建置途中遊戲啟動會中止該次建置（並有所表示），不影響之後的建置；
    /// 建置先完成的話則不受打擾。
    #[test]
    fn the_game_starting_ends_the_build() {
        let builds = map_process::Builds::default();
        let finished = AtomicBool::new(false);
        let looks = std::sync::atomic::AtomicUsize::new(0);
        // 遊戲在第三次查看時啟動。
        let running = || looks.fetch_add(1, Ordering::Relaxed) >= 2;
        let started = Instant::now();
        assert!(interrupt_build_if_game_starts(&finished, &builds, &running));
        assert_eq!(looks.load(Ordering::Relaxed), 3);
        assert!(
            started.elapsed() >= GAME_POLL_INTERVAL * 2,
            "looks every {:?}: {:?}",
            GAME_POLL_INTERVAL,
            started.elapsed()
        );
        assert!(builds.take_interrupted(), "the build running ended");
        assert!(!builds.take_interrupted(), "not the next");
        assert!(!builds.stopped(), "the builds after it go on");

        let finished = AtomicBool::new(false);
        let started = Instant::now();
        let ended = std::thread::scope(|scope| {
            let watcher = scope.spawn(|| interrupt_build_if_game_starts(&finished, &builds, &|| false));
            std::thread::sleep(Duration::from_millis(300));
            finished.store(true, Ordering::Release);
            watcher.join().unwrap()
        });
        assert!(!ended);
        assert!(started.elapsed() < Duration::from_secs(1), "lets go once the build's finished");
        assert!(!builds.take_interrupted());
    }

    /// 監看句柄被丟棄（主機運行結束）後，其執行緒隨之消失，不與下一輪並行。
    #[test]
    fn a_map_watch_ends_with_its_handle() {
        let maps = std::env::temp_dir().join(format!("westplay-watch-ends-{}", std::process::id()));
        let setup = Arc::new(SetUpGame::new(Vec::new()));
        let settings = Arc::new(SharedSettings::new(crate::settings::Settings::default()));
        // 如有建置器一般：丟棄時等待執行緒結束。
        let watch = MapWatch::start(maps.clone(), setup, settings, Some(PathBuf::from("no-such-builder.exe")));
        std::thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        drop(watch);
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        let _ = std::fs::remove_dir_all(&maps);
    }

    #[test]
    fn asks_made_before_a_look_add_up() {
        let setup = SetUpGame::new(Vec::new());
        let names = |names: &[&str]| Some(names.iter().map(|name| name.to_string()).collect::<Vec<_>>());
        setup.prepare_maps_again(names(&["europe-1"]));
        setup.prepare_maps_again(names(&["europe-2"]));
        let asked = setup.take_pending_rebuild().unwrap();
        assert!(asked.covers(Path::new("maps/europe-1")) && asked.covers(Path::new("maps/europe-2")));
        assert!(!asked.covers(Path::new("maps/europe-3")));
        assert_eq!(setup.take_pending_rebuild(), None, "taken once");
        // 全部加上指定其中一些：仍是全部。
        setup.prepare_maps_again(names(&["europe-1"]));
        setup.prepare_maps_again(None);
        assert!(setup.take_pending_rebuild().unwrap().covers(Path::new("maps/europe-3")));
        assert_eq!(setup.lock_shared().rebuild_requests, 4);
    }

    fn requirement_fixture(dirs: &[&str], folder: &str, allowed: bool) -> MapRequirement {
        MapRequirement {
            owner_game: Game {
                kind: Kind::Ets2,
                dir: PathBuf::from("game"),
                found_by: westplay_setup::game::FoundBy::Steam,
                version: None,
                dlcs: vec![],
            },
            representative: profiles::Profile::new_player(Kind::Ets2),
            member_dirs: dirs.iter().map(PathBuf::from).collect(),
            output_dir: PathBuf::from(folder),
            source_fingerprint: serde_json::json!({ "mods": [] }),
            language_code: None,
            permitted: allowed,
            is_tmp: false,
            is_tmp_promods: false,
        }
    }

    /// 分層載入：帶模組的建置確保共用基礎層就緒，同地圖的原版檔案其後已就緒、不再重建；
    /// 尚未建好的原版地圖、或另一張地圖，則不算。
    #[test]
    fn a_modded_build_leaves_the_vanilla_base_ready() {
        let root = std::env::temp_dir().join(format!("yestplay-base-ready-{}", std::process::id()));
        let base_folder = root.join("europe-base");
        std::fs::create_dir_all(&base_folder).unwrap();
        std::fs::write(base_folder.join("map.json"), r#"{ "source": { "mods": [] } }"#).unwrap();
        let mut modded = requirement_fixture(&["profiles/1"], "maps/europe-modded", true);
        modded.representative.mods = vec![profiles::Mod {
            package: "promods".into(),
            name: "ProMods".into(),
            files: None,
            categories: Vec::new(),
            author: None,
            map: profiles::MapContent {
                sectors: vec!["europe".into()],
                definitions: true,
                hidden: false,
            },
            problem: None,
        }];
        let mut vanilla = requirement_fixture(&["profiles/2"], "maps/europe-base", true);
        vanilla.output_dir = base_folder.clone();
        assert!(base_layer_satisfied_by(&modded, &vanilla), "same map, base built: ready");
        // 尚未建好：仍要建置。
        let unbuilt = requirement_fixture(&["profiles/3"], "maps/europe-unbuilt", true);
        assert!(!base_layer_satisfied_by(&modded, &unbuilt));
        // 另一張地圖：不是這次建置的基礎層。
        let mut other_map = requirement_fixture(&["profiles/4"], "maps/grandutopia-base", true);
        other_map.output_dir = base_folder.clone();
        other_map.representative.map = "grandutopia".into();
        assert!(!base_layer_satisfied_by(&modded, &other_map));
        // 原版建置不會為帶模組的檔案確保任何基礎層。
        assert!(!base_layer_satisfied_by(&vanilla, &modded));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 每個檔案的地圖與地圖模組連同其地圖狀態交給伴隨程式，按今次查看的檔案內容：
    /// 已停用的模組離開該行，讀不懂的計入數目，其他模組不具名。
    #[test]
    fn tells_the_companion_what_each_profile_plays_now() {
        let a_mod = |name: &str, sectors: &[&str], definitions: bool, problem: Option<&str>| profiles::Mod {
            package: name.to_owned(),
            name: name.to_owned(),
            files: Some(PathBuf::from(name)),
            categories: Vec::new(),
            author: None,
            map: profiles::MapContent {
                sectors: sectors.iter().map(|map| (*map).to_owned()).collect(),
                definitions,
                hidden: false,
            },
            problem: problem.map(str::to_owned),
        };
        let mut with_mod = requirement_fixture(&["profiles/57"], "maps/europe-a", true);
        with_mod.representative.map = "europe".into();
        with_mod.representative.mods = vec![
            a_mod("Grand Utopia", &["grandutopia"], true, None),
            a_mod("A truck", &[], false, None),
            a_mod("Broken roads", &["europe"], false, Some("unreadable")),
        ];
        let plain = requirement_fixture(&["profiles/58"], "maps/europe-b", true);
        let told = companion_rows(
            &[with_mod, plain],
            &[MapStatus::Queued, MapStatus::Queued],
            &LeftOutCache::default(),
        );
        assert_eq!(told[0].map, "europe");
        assert_eq!(told[0].map_mods, ["Grand Utopia", "Broken roads"]);
        assert_eq!(told[0].unreadable, 1);
        assert_eq!(told[1].map_mods, Vec::<String>::new(), "turned off: none named");
        let json = serde_json::to_value(&told[1]).unwrap();
        assert_eq!(json["map"], "europe");
        assert!(json.get("mapMods").is_none() && json.get("unreadable").is_none());
    }

    #[test]
    fn removes_the_maps_no_profile_wants() {
        let maps = std::env::temp_dir().join(format!("westplay-unused-maps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&maps);
        let map = |name: &str| {
            let folder = maps.join(name);
            std::fs::create_dir_all(folder.join("tiles-1")).unwrap();
            std::fs::write(folder.join("map.json"), "{}").unwrap();
            folder
        };
        // 兩張有人需要的（檔案的、TruckersMP 的）、一張昔日貨車模組誤生的（無人需要）、
        // 一個名稱像地圖但無清單的資料夾、玩家自己的另一個資料夾、TruckersMP 的記錄。
        let (played, truckersmp, old) =
            (map("europe-cbf29ce484222325"), map("europe-6350e2ab6a0e4959"), map("europe-9d0794bb7c00b91b"));
        std::fs::create_dir_all(maps.join("europe-0123456789abcdef")).unwrap();
        std::fs::create_dir_all(maps.join("my maps")).unwrap();
        // 一張先前移除到一半的（清單已去、圖磚尚在），和一張已改名在離開途中的。
        let half = maps.join("europe-6c17f8cb18ac028c");
        std::fs::create_dir_all(half.join("tiles-2").join("14")).unwrap();
        let leaving = maps.join("europe-1111111111111111.removing");
        std::fs::create_dir_all(leaving.join("tiles-3")).unwrap();
        std::fs::write(maps.join(tmp_session_record_name(Kind::Ets2, false)), "[]").unwrap();
        let requirements = [
            requirement_fixture(&["profiles/57"], played.to_str().unwrap(), true),
            requirement_fixture(&["TruckersMP"], truckersmp.to_str().unwrap(), true),
        ];
        // 尚未找到任何檔案（只有新玩家的地圖）：甚麼都不移除。
        let new_player = [requirement_fixture(&[""], played.to_str().unwrap(), true)];
        prune_unwanted_maps(&maps, &new_player, &mut HashSet::new());
        assert!(old.is_dir());
        prune_unwanted_maps(&maps, &requirements, &mut HashSet::new());
        assert!(!old.exists() && !half.exists() && !leaving.exists());
        assert!(!maps.join("europe-9d0794bb7c00b91b.removing").exists());
        assert!(played.join("tiles-1").is_dir() && truckersmp.join("map.json").is_file());
        assert!(maps.join("europe-0123456789abcdef").is_dir() && maps.join("my maps").is_dir());
        assert!(maps.join(tmp_session_record_name(Kind::Ets2, false)).is_file());
        let _ = std::fs::remove_dir_all(&maps);
    }

    #[test]
    fn every_profile_has_its_maps_state() {
        // 遊玩檔案的地圖、一張兩個檔案共用的、一個新玩家的（無檔案資料夾），
        // 以及 ETS2 之後一個 ATS 檔案的。
        let mut ats = requirement_fixture(&["ats/d"], "maps/usa-1", true);
        ats.owner_game.kind = Kind::Ats;
        let requirements = [
            requirement_fixture(&["p/a"], "maps/europe-1", true),
            requirement_fixture(&["p/b", "p/c"], "maps/europe-2", true),
            ats,
        ];
        let states = [MapStatus::Ready, MapStatus::Queued, MapStatus::Queued];
        let listed: Vec<(Kind, String, MapStatus)> =
            companion_rows(&requirements, &states, &LeftOutCache::default())
                .into_iter()
                .map(|each| (each.game, each.dir, each.status))
                .collect();
        assert_eq!(
            listed,
            [
                (Kind::Ets2, "p/a".to_owned(), MapStatus::Ready),
                (Kind::Ets2, "p/b".to_owned(), MapStatus::Queued),
                (Kind::Ets2, "p/c".to_owned(), MapStatus::Queued),
                (Kind::Ats, "ats/d".to_owned(), MapStatus::Queued),
            ]
        );
        let none = companion_rows(
            &[requirement_fixture(&[""], "maps/europe-1", true)],
            &[MapStatus::Ready],
            &LeftOutCache::default(),
        );
        assert!(none.is_empty());
    }

    /// 一張地圖被略過的模組，清單不變時只讀一次，清單重寫後才再讀。
    #[test]
    fn a_maps_left_out_mods_are_read_again_only_once_it_is_built_again() {
        let folder = std::env::temp_dir().join(format!("westplay-left-outs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let manifest = |names: &[&str], seconds: u64| {
            let left: Vec<serde_json::Value> =
                names.iter().map(|name| serde_json::json!({ "name": name, "error": "e" })).collect();
            std::fs::write(folder.join("map.json"), serde_json::json!({ "leftOut": left }).to_string()).unwrap();
            let file = std::fs::File::options().write(true).open(folder.join("map.json")).unwrap();
            file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)).unwrap();
        };
        let cache = LeftOutCache::default();
        manifest(&["a"], 1_000);
        assert_eq!(cache.names_for(&folder), ["a"]);
        // 同一份清單（寫入時間不變）：沿用已讀的。
        std::fs::write(folder.join("map.json"), "not read").unwrap();
        let file = std::fs::File::options().write(true).open(folder.join("map.json")).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000)).unwrap();
        drop(file);
        assert_eq!(cache.names_for(&folder), ["a"]);
        // 重新建置後：再讀一次。
        manifest(&["b"], 2_000);
        assert_eq!(cache.names_for(&folder), ["b"]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_maps_that_failed_are_kept_and_read_again() {
        let maps = std::env::temp_dir().join(format!("westplay-failed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&maps);
        assert!(read_failure_ledger(&maps).is_empty(), "none kept");
        let mut ledger = FailureLedger::new();
        ledger.insert(maps.join("europe-1"), (serde_json::json!({ "builder": 45 }), "it crashed".into()));
        persist_failure_ledger(&maps, &ledger);
        assert_eq!(read_failure_ledger(&maps), ledger);
        ledger.clear();
        persist_failure_ledger(&maps, &ledger);
        assert!(!maps.join(FAILURE_LEDGER_FILE).exists(), "none: no file");
        let _ = std::fs::remove_dir_all(&maps);
    }

    #[test]
    fn a_failed_map_is_tried_again_only_once_what_its_built_from_changes() {
        let mut requirement = requirement_fixture(&["p/a"], "maps-that-are-not-here/europe-1", true);
        let mut ledger = FailureLedger::new();
        let none = HashSet::new();
        assert_eq!(resting_state(&requirement, &ledger, &none), MapStatus::Queued);
        ledger.insert(
            requirement.output_dir.clone(),
            (requirement.source_fingerprint.clone(), "sector version 903".into()),
        );
        assert_eq!(
            resting_state(&requirement, &ledger, &none),
            MapStatus::Failed { error: "sector version 903".into() }
        );
        // 玩家要求重新準備：失敗記錄先放一邊，重新建置。
        assert_eq!(
            resting_state(&requirement, &ledger, &HashSet::from([requirement.output_dir.clone()])),
            MapStatus::Queued
        );
        // 遊戲出了熱修復：來源視為相同，仍然失敗。
        let at = |game: &str| serde_json::json!({ "game": game, "mods": ["a"] });
        ledger.insert(requirement.output_dir.clone(), (at("1.62.3.2"), "sector version 903".into()));
        requirement.source_fingerprint = at("1.62.3.3");
        assert_eq!(
            resting_state(&requirement, &ledger, &none),
            MapStatus::Failed { error: "sector version 903".into() }
        );
        // 模組更新了：重新建置。
        requirement.source_fingerprint = serde_json::json!({ "mods": ["updated"] });
        assert_eq!(resting_state(&requirement, &ledger, &none), MapStatus::Queued);
        // 不獲允許的：永不建置，即使被要求重新準備。
        let hvt = requirement_fixture(&["p/h"], "maps/hvtmap-1", false);
        assert_eq!(
            resting_state(&hvt, &ledger, &HashSet::from([hvt.output_dir.clone()])),
            MapStatus::NotAllowed
        );
    }

    #[test]
    fn tells_what_the_build_is_doing() {
        let at = |stage, done| MapStage::from_progress(&Progress { stage, done, size: None });
        assert_eq!(at(Stage::Reading, 0.0), MapStage::Reading);
        assert_eq!(at(Stage::Drawing, share::READING), MapStage::Drawing);
        assert_eq!(at(Stage::Tiles, share::TILES), MapStage::Tiles);
        assert_eq!(at(Stage::Tiles, share::SAVING), MapStage::Saving);
        assert_eq!(at(Stage::Done, 1.0), MapStage::Saving);
    }

    #[test]
    fn tells_the_companion_the_maps_state() {
        let json = |status: MapStatus| serde_json::to_value(status).unwrap();
        assert_eq!(
            json(MapStatus::Building { done: 0.5, stage: MapStage::Drawing }),
            serde_json::json!({ "state": "building", "done": 0.5, "stage": "drawing" })
        );
        assert_eq!(
            json(MapStatus::WaitingForGame { stopped: false }),
            serde_json::json!({ "state": "waitingForGame" })
        );
        assert_eq!(
            json(MapStatus::WaitingForGame { stopped: true }),
            serde_json::json!({ "state": "waitingForGame", "stopped": true })
        );
        assert_eq!(
            json(MapStatus::WaitingForMemory { needed: 3, free: 1 }),
            serde_json::json!({ "state": "waitingForMemory", "needed": 3, "free": 1 })
        );
    }

    /// 空閒記憶體足夠便建置；總量足夠但此刻不夠空閒便等待；
    /// 總量本來就不足的照樣建置（等下去也永遠不夠）。
    #[test]
    fn waits_for_memory_only_when_it_will_come() {
        const GB: u64 = 1_000_000_000;
        assert_eq!(memory_shortfall(Some((10 * GB, 32 * GB))), None);
        assert_eq!(memory_shortfall(Some((2 * GB, 32 * GB))), Some(2 * GB));
        assert_eq!(memory_shortfall(Some((GB, 3 * GB))), None);
        assert_eq!(memory_shortfall(None), None);
        let (free, total) = physical_memory().expect("Windows says");
        assert!(free > 0 && total >= free);
    }

    // -- 補充邊界測試 -------------------------------------------------------

    #[test]
    fn map_folder_names_at_the_boundary() {
        assert!(looks_like_map_folder_name("europe-0123456789abcdef"));
        assert!(looks_like_map_folder_name("my-map-0123456789ABCDEF"));
        assert!(!looks_like_map_folder_name("europe-0123456789abcde"), "15 hex digits");
        assert!(!looks_like_map_folder_name("europe-0123456789abcdef0"), "17 hex digits");
        assert!(!looks_like_map_folder_name("europe-0123456789abcdeg"), "not hex");
        assert!(!looks_like_map_folder_name("-0123456789abcdef"), "no map name");
        assert!(!looks_like_map_folder_name("europe"));
        assert!(!looks_like_map_folder_name(""));
    }

    #[test]
    fn memory_shortfall_at_the_exact_threshold() {
        assert_eq!(memory_shortfall(Some((MEMORY_NEEDED, MEMORY_NEEDED))), None, "exactly enough free");
        assert_eq!(
            memory_shortfall(Some((MEMORY_NEEDED - 1, MEMORY_NEEDED))),
            Some(MEMORY_NEEDED - 1),
            "one byte short"
        );
        assert_eq!(memory_shortfall(Some((0, MEMORY_NEEDED - 1))), None, "total below the threshold");
    }

    #[test]
    fn truckersmp_record_names_are_all_distinct() {
        let names = [
            tmp_session_record_name(Kind::Ets2, false),
            tmp_session_record_name(Kind::Ats, false),
            tmp_session_record_name(Kind::Ets2, true),
            tmp_session_record_name(Kind::Ats, true),
        ];
        assert_eq!(
            names,
            ["truckersmp.json", "truckersmp-ats.json", "truckersmp-promods.json", "truckersmp-ats-promods.json"]
        );
    }

    #[test]
    fn rebuild_scope_covers_at_the_boundary() {
        assert!(RebuildScope::EveryMap.covers(Path::new("/")));
        let named = RebuildScope::NamedFolders(["europe-1".to_string()].into_iter().collect());
        assert!(named.covers(Path::new("maps/europe-1")));
        assert!(!named.covers(Path::new("maps/europe-2")));
        assert!(!named.covers(Path::new("/")), "no file name to match");
    }

    #[test]
    fn progress_thresholds_at_the_boundary() {
        assert!(progress_log_due(Stage::Drawing, Some(Stage::Drawing), 0.05, 0.0));
        assert!(!progress_log_due(Stage::Drawing, Some(Stage::Drawing), 0.049, 0.0));
        assert!(progress_log_due(Stage::Tiles, Some(Stage::Drawing), 0.0, 0.0), "stage changed");
        assert!(progress_log_due(Stage::Reading, None, 0.0, -1.0), "first report");
        assert!(progress_send_due(MapStage::Drawing, Some(MapStage::Drawing), 0.01, 0.0));
        assert!(!progress_send_due(MapStage::Drawing, Some(MapStage::Drawing), 0.009, 0.0));
        assert!(progress_send_due(MapStage::Tiles, Some(MapStage::Drawing), 0.0, 0.0), "stage changed");
    }

    #[test]
    fn small_helpers_at_zero() {
        assert!(count_is_zero(&0));
        assert!(!count_is_zero(&1));
        assert_eq!(format_gibibytes(0), "0.0 GB");
        assert_eq!(path_file_name(Path::new("maps/europe-1")).as_deref(), Some("europe-1"));
        assert_eq!(path_file_name(Path::new("/")), None);
    }
}
