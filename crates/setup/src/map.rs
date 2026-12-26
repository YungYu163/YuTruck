//! 玩家檔案所玩地圖的準備工作：按遊戲本體、DLC 與檔案啟用的地圖模組，
//! 在資料夾內為每一種組合各備一份地圖。原版檔案與 ProMods 檔案互不共用成品；
//! 只有來源真的改變（遊戲版本、DLC、模組檔案、語言或建置方式）才重新準備。
//!
//! 來源紀錄寫進地圖清單，只記模組檔案名、大小與修改時間，絕不記顯示名稱，
//! 因為授權檔的顯示名稱可能夾帶玩家金鑰。
//!
//! 整張地圖的準備耗用數 GB 記憶體，因此只在遊戲關閉時進行；遊戲一啟動，
//! 進行中的準備便停下，駕駛室先沿用舊地圖，待關閉遊戲後再補做。

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::json;
use yestplay_mapdata::archive::Archive;
use yestplay_mapdata::export::{self, ExportError, Options, Progress, Summary};
use yestplay_mapdata::files::{FileError, GameFiles, Mount};
use yestplay_mapdata::world::MapError;

use crate::game::{self, Game};
use crate::profiles::{Mod, Profile};

// ---------------------------------------------------------------------------
// 版本與型別
// ---------------------------------------------------------------------------

/// 地圖建置方式的版本：只要新做法令舊成品不再等同今日會建出的地圖，便遞增。
/// 歷代遞增涵蓋掛載次序、路線圖、國家與時區、建築形狀、隧道、服務區、
/// 高架道路、ATS 海岸與 DLC 範圍、舊格式模型、紅綠燈位置圖層、
/// 車道虛線圖層等變化；
/// 15 是唯一只影響
/// 「曾漏讀模組」地圖的一代，見下方清單。
pub const BUILDER_VERSION: u32 = 84;

/// 只影響曾漏讀模組之地圖的建置代別：舊地圖若沒有漏讀任何模組，
/// 且其後每一代都在此清單內，便視同今日成品，不必重建。
const ONLY_LEFT_OUT_BUILDERS: &[u32] = &[15];

/// 舊版地圖存放漏讀模組清單的檔名；新版改寫進清單本身。
const LEGACY_LEFT_OUT_NAME: &str = "left-out.json";

/// 地圖未能建置的原因。
#[derive(Debug)]
pub enum BuildError {
    /// 遊戲正在運行；地圖須待遊戲關閉後才建。
    GameRunning,
    Export(ExportError),
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::GameRunning => write!(f, "the game is running: the map is built once it's closed"),
            Self::Export(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for BuildError {}

impl From<ExportError> for BuildError {
    fn from(error: ExportError) -> Self {
        Self::Export(error)
    }
}

impl From<FileError> for BuildError {
    fn from(error: FileError) -> Self {
        Self::Export(ExportError::Files(error))
    }
}

/// 一次成功建置的成果：成品資料夾、內容摘要，以及被漏讀的地圖模組。
pub struct Built {
    pub folder: PathBuf,
    pub summary: Summary,
    pub left_out: Vec<LeftOut>,
}

/// 被排除在地圖之外的模組：其檔案無法讀取（損壞或受保護），
/// 地圖改以其餘模組建置。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LeftOut {
    /// 模組管理器顯示的名稱。
    pub name: String,
    /// 無法讀取的內容與原因。
    pub error: String,
}

// ---------------------------------------------------------------------------
// 成品位置與來源紀錄
// ---------------------------------------------------------------------------

/// 檔案所玩地圖的成品資料夾：地圖名加模組組合的短雜湊，
/// 每種組合各佔一個資料夾。
pub fn folder(maps: &Path, profile: &Profile) -> PathBuf {
    let packages: Vec<&str> = profile.map_mods().map(|entry| entry.package.as_str()).collect();
    maps.join(format!("{}-{:016x}", profile.map, hash_mod_names(packages.join("\n").as_bytes())))
}

/// 現在若要建置，來源會是甚麼：建置代別、遊戲版本、DLC、地圖、
/// 各地圖模組的檔案印記，以及語言。
pub fn source(game: &Game, profile: &Profile, language: Option<&str>) -> serde_json::Value {
    let mods: Vec<_> = profile
        .map_mods()
        .map(|entry| {
            let (size, modified) = entry.files.as_deref().map(file_stamp).unwrap_or((0, 0));
            json!({ "package": entry.package, "size": size, "modified": modified })
        })
        .collect();
    json!({
        "builder": BUILDER_VERSION,
        "game": game.version.map(|version| version.to_string()),
        "dlcs": game.dlcs,
        "map": profile.map,
        "mods": mods,
        "language": language,
    })
}

/// 成品資料夾內的現有地圖，是否已不是 `source` 所描述的來源建出的。
pub fn needs_building(folder: &Path, source: &serde_json::Value) -> bool {
    let Some(recorded) = export::built_from(folder) else { return true };
    if same_source(&recorded, source) {
        return false;
    }
    // 舊代別若只差在漏讀模組、而該地圖沒有漏讀，便按今日代別再比一次。
    let recorded_builder = recorded["builder"].as_u64().unwrap_or(0);
    if differs_only_by_left_out(recorded_builder, BUILDER_VERSION, ONLY_LEFT_OUT_BUILDERS)
        && left_out(folder).is_empty()
    {
        let mut upgraded = recorded;
        upgraded["builder"] = json!(BUILDER_VERSION);
        return !same_source(&upgraded, source);
    }
    true
}

/// 兩份來源是否等同：遊戲版本只比到發行號（1.62.3.2 的 1.62），
/// 熱修補不觸發全體重建，發行更新才會；紀錄仍保留完整版本供日誌查閱。
pub fn same_source(built: &serde_json::Value, source: &serde_json::Value) -> bool {
    trim_to_release(built) == trim_to_release(source)
}

/// 把來源紀錄的遊戲版本截到首兩個數字，其餘欄位原樣保留。
fn trim_to_release(source: &serde_json::Value) -> serde_json::Value {
    let mut trimmed = source.clone();
    if let Some(version) = trimmed["game"].as_str() {
        let release: Vec<&str> = version.split('.').take(2).collect();
        trimmed["game"] = json!(release.join("."));
    }
    trimmed
}

/// 舊代別地圖是否只可能因漏讀模組而與今日不同：
/// 代別較舊，且其後每一代都在 `only` 清單內。
fn differs_only_by_left_out(builder: u64, today: u32, only: &[u32]) -> bool {
    builder < u64::from(today)
        && (builder + 1..=u64::from(today)).all(|since| only.iter().any(|&listed| u64::from(listed) == since))
}

// ---------------------------------------------------------------------------
// 掛載遊戲與模組
// ---------------------------------------------------------------------------

/// 把遊戲與檔案的地圖模組按遊戲載入次序疊起：檔案由模組管理器底部列到頂部，
/// 頂部覆蓋下方，故按列出次序逐個掛上。
pub fn mount(game: &Game, profile: &Profile) -> Result<GameFiles, FileError> {
    mount_excluding(game, profile, &[])
}

/// 同上，但跳過檔案路徑列在 `excluded` 的模組（先前讀取失敗者）。
fn mount_excluding(game: &Game, profile: &Profile, excluded: &[PathBuf]) -> Result<GameFiles, FileError> {
    let mut files = GameFiles::install(&game.dir)?;
    for entry in profile.map_mods() {
        if entry.files.as_ref().is_some_and(|path| excluded.contains(path)) {
            continue;
        }
        if let Some(mounted) = open_mod_mount(entry)? {
            files.mount(mounted);
        }
    }
    Ok(files)
}

/// 開啟單一模組的掛載：資料夾直接掛，封存檔則解開掛；
/// 沒有檔案的模組回傳 `None`。
fn open_mod_mount(entry: &Mod) -> Result<Option<Mount>, FileError> {
    let Some(path) = entry.files.as_deref() else { return Ok(None) };
    if path.is_dir() {
        return Ok(Some(Mount::Folder(path.to_path_buf())));
    }
    Archive::open(path).map(|archive| Some(Mount::Archive(archive))).map_err(|error| FileError {
        path: String::new(),
        mount: path.to_path_buf(),
        error,
    })
}

// ---------------------------------------------------------------------------
// 漏讀模組清單
// ---------------------------------------------------------------------------

/// 讀取一份 JSON 檔；讀不到或格式不符一律回傳 `None`。
fn read_json_file(path: PathBuf) -> Option<serde_json::Value> {
    std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
}

/// 成品地圖漏讀了哪些模組：優先讀清單內的欄位，舊地圖則讀舊檔名。
pub fn left_out(folder: &Path) -> Vec<LeftOut> {
    if let Some(recorded) = read_json_file(folder.join("map.json")).and_then(|manifest| manifest.get("leftOut").cloned())
    {
        return serde_json::from_value(recorded).unwrap_or_default();
    }
    read_json_file(folder.join(LEGACY_LEFT_OUT_NAME))
        .and_then(|recorded| serde_json::from_value(recorded).ok())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 建置主流程
// ---------------------------------------------------------------------------

/// 若檔案帶有地圖模組，先確保共用的基礎層（同一地圖、無模組）已建好，
/// 令之後的原版檔案可即時開啟；基礎層佔整體進度的前段。
/// 回傳是否真的做了分層（影響後段進度換算）。
fn ensure_base_layer(
    game: &Game,
    profile: &Profile,
    language: Option<&str>,
    maps: &Path,
    stop: &Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    progress: &mut dyn FnMut(Progress),
) -> Result<bool, BuildError> {
    if profile.map_mods().next().is_none() {
        return Ok(false);
    }
    let mut base_profile = profile.clone();
    base_profile.mods.clear();
    let base_out = folder(maps, &base_profile);
    if !needs_building(&base_out, &source(game, &base_profile, language)) {
        return Ok(false);
    }
    let mut scaled = |p: Progress| progress(Progress { stage: p.stage, done: p.done * 0.4, size: p.size });
    build(game, &base_profile, language, maps, stop.clone(), &mut scaled)?;
    Ok(true)
}

/// 組裝匯出選項：語言、來源紀錄、停止旗標、遊戲時區，
/// 以及 ATS 專屬的海面與 DLC 守衛處理。
fn export_options(
    game: &Game,
    profile: &Profile,
    language: Option<&str>,
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> Options {
    Options {
        map: profile.map.clone(),
        language: language.map(str::to_owned),
        around: None,
        source: Some(source(game, profile, language)),
        stop,
        game_zone: Some(game.kind.sdk_time_zone()),
        sea_by_nearest: game.kind == game::Kind::Ats,
        // ATS 地圖含全部州份，各由其 DLC 守衛：只畫玩家擁有的部分；
        // 守衛清單讀自遊戲執行檔，讀不到便整張畫出並由主機說明。
        dlc_guards: (game.kind == game::Kind::Ats)
            .then(|| std::fs::read(game.dir.join(game.kind.executable())).ok())
            .flatten()
            .and_then(|exe| yestplay_mapdata::dlc::read_guards(&exe)),
        left_out: None,
        water_held: false,
    }
}

/// 建置檔案所玩的地圖到其成品資料夾，並回報進度；遊戲運行中不建。
/// 讀不到的模組會被排除、改以其餘模組從頭再建（進度倒退），
/// 而不是整張地圖放棄——遊戲本身也是能讀多少讀多少。
pub fn build(
    game: &Game,
    profile: &Profile,
    language: Option<&str>,
    maps: &Path,
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    progress: &mut dyn FnMut(Progress),
) -> Result<Built, BuildError> {
    if game::running() {
        return Err(BuildError::GameRunning);
    }
    let layered = ensure_base_layer(game, profile, language, maps, &stop, progress)?;
    let out = folder(maps, profile);
    let mut options = export_options(game, profile, language, stop);
    let mut skipped_paths: Vec<PathBuf> = Vec::new();
    let mut excluded_mods: Vec<LeftOut> = Vec::new();
    loop {
        // 至今排除的模組，隨地圖一併寫進清單。
        options.left_out =
            Some(serde_json::to_value(&excluded_mods).map_err(|error| ExportError::Io(error.into()))?);
        let attempt = mount_excluding(game, profile, &skipped_paths).map_err(BuildError::from).and_then(|files| {
            if layered {
                let mut scaled =
                    |p: Progress| progress(Progress { stage: p.stage, done: 0.4 + p.done * 0.6, size: p.size });
                Ok(export::export(&files, &options, &out, &mut scaled)?)
            } else {
                Ok(export::export(&files, &options, &out, progress)?)
            }
        });
        let error = match attempt {
            Ok(summary) => {
                // 舊版存放漏讀清單的檔案不再讀取，清單已接管，順手移除。
                let _ = std::fs::remove_file(out.join(LEGACY_LEFT_OUT_NAME));
                return Ok(Built { folder: out, summary, left_out: excluded_mods });
            }
            Err(error) => error,
        };
        let culprit = culprit_mod(&error, profile)
            .filter(|entry| entry.files.as_ref().is_some_and(|path| !skipped_paths.contains(path)));
        let Some(entry) = culprit else { return Err(error) };
        excluded_mods.push(LeftOut { name: entry.name.clone(), error: error.to_string() });
        skipped_paths.extend(entry.files.clone());
    }
}

/// 建置失敗若源於某個地圖模組的檔案讀不到，找出該模組；
/// 遊戲本體讀不到則無從排除，回傳 `None`。
fn culprit_mod<'a>(error: &BuildError, profile: &'a Profile) -> Option<&'a Mod> {
    let origin = match error {
        BuildError::Export(ExportError::Files(inner) | ExportError::Map(MapError::File(inner))) => &inner.mount,
        BuildError::Export(ExportError::Map(MapError::Sector { from: Some(from), .. })) => from,
        _ => return None,
    };
    profile.map_mods().find(|entry| entry.files.as_deref() == Some(origin.as_path()))
}

// ---------------------------------------------------------------------------
// 檔案印記與雜湊
// ---------------------------------------------------------------------------

/// 檔案或資料夾的大小與最後修改時間（1970 年起秒數），用來察覺模組更新。
/// 資料夾取全部檔案大小總和，以及檔案與子資料夾中最新的時間；
/// 只看資料夾本身會漏掉深層檔案的變更。
fn file_stamp(path: &Path) -> (u64, u64) {
    fn modified_seconds(metadata: &std::fs::Metadata) -> u64 {
        let since = metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        since.map_or(0, |since| since.as_secs())
    }
    let Ok(metadata) = std::fs::metadata(path) else { return (0, 0) };
    if !metadata.is_dir() {
        return (metadata.len(), modified_seconds(&metadata));
    }
    let (mut total_size, mut newest) = (0u64, modified_seconds(&metadata));
    let mut pending = vec![path.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in std::fs::read_dir(&current).into_iter().flatten().flatten() {
            let Ok(entry_metadata) = entry.metadata() else { continue };
            newest = newest.max(modified_seconds(&entry_metadata));
            if entry_metadata.is_dir() {
                pending.push(entry.path());
            } else {
                total_size += entry_metadata.len();
            }
        }
    }
    (total_size, newest)
}

/// FNV-1a 64 位雜湊：為模組組合取一個短而穩定的名字。
fn hash_mod_names(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{FoundBy, Kind, Version};
    use crate::profiles::MapContent;

    fn make_mod(package: &str, sectors: &[&str], definitions: bool) -> Mod {
        Mod {
            package: package.into(),
            name: package.into(),
            files: None,
            categories: vec![],
            author: None,
            map: MapContent { sectors: sectors.iter().map(|s| (*s).to_owned()).collect(), definitions, hidden: false },
            problem: None,
        }
    }

    fn make_profile(map: &str, mods: Vec<Mod>) -> Profile {
        Profile { name: "P".into(), dir: PathBuf::new(), cloud: false, last_saved: None, map: map.into(), mods }
    }

    fn make_game() -> Game {
        Game {
            kind: Kind::Ets2,
            dir: PathBuf::new(),
            found_by: FoundBy::Steam,
            version: Some(Version([1, 61, 1, 9])),
            dlcs: vec!["dlc_east".into()],
        }
    }

    #[test]
    fn mounts_the_mod_managers_top_over_those_below() {
        // 兩個模組帶同一檔案；檔案由模組管理器底部列到頂部，
        // 頂部者應覆蓋下方者。
        let root = std::env::temp_dir().join(format!("yestplay-mount-{}", std::process::id()));
        let with_city = |name: &str| {
            let dir = root.join(name);
            std::fs::create_dir_all(dir.join("def")).unwrap();
            std::fs::write(dir.join("def").join("city.sii"), name).unwrap();
            dir
        };
        let as_mod = |name: &str| Mod { files: Some(with_city(name)), ..make_mod(name, &[], true) };
        let (below, top) = (as_mod("below"), as_mod("top"));
        let game = Game { dir: root.join("game"), ..make_game() };
        std::fs::create_dir_all(&game.dir).unwrap();
        let files = mount(&game, &make_profile("europe", vec![below.clone(), top.clone()])).unwrap();
        assert_eq!(files.read("/def/city.sii").unwrap().unwrap(), b"top");
        // 次序對調，勝出者亦對調。
        let files = mount(&game, &make_profile("europe", vec![top, below])).unwrap();
        assert_eq!(files.read("/def/city.sii").unwrap().unwrap(), b"below");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 資料夾模組深處的檔案改變（先大小、後時間），印記都要跟著變。
    #[test]
    fn a_folder_mods_stamp_changes_with_a_file_deep_in_it() {
        let dir = std::env::temp_dir().join(format!("yestplay-stamp-{}", std::process::id()));
        let deep = dir.join("map").join("europe");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("sec+0000+0000.base"), b"12345").unwrap();
        std::fs::write(dir.join("manifest.sii"), b"ab").unwrap();
        let first = file_stamp(&dir);
        assert_eq!(first.0, 7, "every file's size");
        std::fs::write(deep.join("sec+0000+0000.base"), b"1234567").unwrap();
        assert_eq!(file_stamp(&dir).0, 9);
        // 大小不變、時間推後：印記的時間部分要變。
        let file = std::fs::File::options().write(true).open(deep.join("sec+0000+0000.base")).unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(120)).unwrap();
        drop(file);
        assert!(file_stamp(&dir).1 > first.1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_mods_left_out_are_the_manifests_or_an_older_maps_file() {
        let dir = std::env::temp_dir().join(format!("yestplay-left-out-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let left = vec![LeftOut { name: "broken".into(), error: "a damaged archive".into() }];
        let write = |name: &str, value: serde_json::Value| std::fs::write(dir.join(name), value.to_string()).unwrap();
        // 新地圖：讀清單內的。
        write("map.json", json!({ "source": null, "leftOut": left }));
        assert_eq!(left_out(&dir), left);
        // 清單優先，舊檔寫甚麼都不再讀。
        write(LEGACY_LEFT_OUT_NAME, json!([{ "name": "other", "error": "e" }]));
        assert_eq!(left_out(&dir), left);
        write("map.json", json!({ "source": null, "leftOut": [] }));
        assert!(left_out(&dir).is_empty());
        // 舊地圖清單沒有該欄位：改讀舊檔。
        write("map.json", json!({ "source": null }));
        assert_eq!(left_out(&dir)[0].name, "other");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_mod_that_cant_be_read_is_named_and_left_out() {
        // 一個完好模組，加一個封存損壞的「模組」。
        let root = std::env::temp_dir().join(format!("yestplay-left-out-{}", std::process::id()));
        let good = root.join("good");
        std::fs::create_dir_all(good.join("def")).unwrap();
        std::fs::write(good.join("def").join("city.sii"), b"good").unwrap();
        let broken = root.join("broken.scs");
        std::fs::write(&broken, b"SCS#not really an archive").unwrap();
        let game = Game { dir: root.join("game"), ..make_game() };
        std::fs::create_dir_all(&game.dir).unwrap();
        let mods = vec![
            Mod { files: Some(good), ..make_mod("good", &[], true) },
            Mod { files: Some(broken.clone()), ..make_mod("broken", &[], true) },
        ];
        let profile = make_profile("europe", mods);

        // 原樣掛載時損壞封存令掛載失敗，且失敗能指出是哪個模組。
        let error = BuildError::from(mount(&game, &profile).err().unwrap());
        assert_eq!(culprit_mod(&error, &profile).map(|m| m.name.as_str()), Some("broken"));
        // 排除它之後，其餘照常掛載讀取。
        let files = mount_excluding(&game, &profile, &[broken]).unwrap();
        assert_eq!(files.read("/def/city.sii").unwrap().unwrap(), b"good");
        // 與模組檔案無關的失敗不指出任何模組：無從排除。
        assert!(culprit_mod(&BuildError::GameRunning, &profile).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn has_a_map_for_each_combination_of_map_mods() {
        let maps = Path::new("maps");
        let truck = make_mod("truck", &[], false);
        let promods = make_mod("promods", &["europe"], true);
        let vanilla = make_profile("europe", vec![truck.clone()]);
        let with_promods = make_profile("europe", vec![truck.clone(), promods.clone()]);
        // 貨車模組不另成一張地圖。
        assert_eq!(folder(maps, &vanilla), folder(maps, &make_profile("europe", vec![])));
        assert_ne!(folder(maps, &vanilla), folder(maps, &with_promods));
        assert!(folder(maps, &with_promods).file_name().unwrap().to_str().unwrap().starts_with("europe-"));
        // ProMods 的模型與素材資料夾雖隱藏，仍可能含路口模型，
        // 故要掛載並另成一張地圖。
        let mut models = make_mod("promods-models", &[], false);
        models.map.hidden = true;
        let with_models = make_profile("europe", vec![truck.clone(), models, promods.clone()]);
        assert_eq!(
            with_models.map_mods().map(|m| m.package.as_str()).collect::<Vec<_>>(),
            ["promods-models", "promods"]
        );
        assert_ne!(folder(maps, &with_models), folder(maps, &with_promods));
        // 獨立地圖有自己的成品。
        let standalone = make_profile("hvtmap", vec![make_mod("rth", &["hvtmap"], true)]);
        assert!(folder(maps, &standalone).file_name().unwrap().to_str().unwrap().starts_with("hvtmap-"));
    }

    #[test]
    fn is_built_again_when_what_it_is_built_from_changes() {
        let profile = make_profile("europe", vec![make_mod("promods", &["europe"], true), make_mod("truck", &[], false)]);
        let source = source(&make_game(), &profile, Some("en_us"));
        assert_eq!(source["mods"].as_array().unwrap().len(), 1);
        assert_eq!(source["game"], "1.61.1.9");
        // 資料夾沒有地圖，或是別人的：要建。
        let dir = std::env::temp_dir().join(format!("yestplay-map-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(needs_building(&dir, &source));
        std::fs::write(dir.join("map.json"), json!({ "source": source }).to_string()).unwrap();
        assert!(!needs_building(&dir, &source));
        // 遊戲熱修補：不重建；發行更新：重建。
        let mut hotfix = source.clone();
        hotfix["game"] = json!("1.61.1.10");
        assert!(!needs_building(&dir, &hotfix));
        let mut updated = source.clone();
        updated["game"] = json!("1.62.0.1");
        assert!(needs_building(&dir, &updated));
        // 其餘來源變化：DLC、模組、語言、建置代別。
        for (field, value) in
            [("dlcs", json!(["dlc_new"])), ("mods", json!([])), ("language", json!("tr_tr")), ("builder", json!(1))]
        {
            let mut changed = source.clone();
            changed[field] = value;
            assert!(needs_building(&dir, &changed), "{field}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_map_an_earlier_builder_made_is_built_again_unless_only_maps_that_left_a_mod_out_changed_since() {
        // 以 15 代為例：14 代成品只差在漏讀模組。
        assert!(differs_only_by_left_out(14, 15, &[15]));
        // 13 代（14 代改了所有地圖）、14 代對 16 代、或同代：都不是。
        assert!(!differs_only_by_left_out(13, 15, &[15]));
        assert!(!differs_only_by_left_out(14, 16, &[15]));
        assert!(!differs_only_by_left_out(15, 15, &[15]));
        // 今日：任何舊代別都要重建，包括曾被保留的 41 至 43 代。
        for builder in [14, 40, 41, 42, 43, u64::from(BUILDER_VERSION) - 1] {
            assert!(!differs_only_by_left_out(builder, BUILDER_VERSION, ONLY_LEFT_OUT_BUILDERS), "built by {builder}");
        }

        let profile = make_profile("europe", vec![make_mod("sud", &["europe"], true)]);
        let source = source(&make_game(), &profile, Some("en_us"));
        let dir = std::env::temp_dir().join(format!("yestplay-map-left-out-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let built_by = |builder: u32| {
            let mut built = source.clone();
            built["builder"] = json!(builder);
            std::fs::write(dir.join("map.json"), json!({ "source": built }).to_string()).unwrap();
        };
        built_by(BUILDER_VERSION);
        assert!(!needs_building(&dir, &source));
        for builder in [41, 42, 43, BUILDER_VERSION - 1] {
            built_by(builder);
            assert!(needs_building(&dir, &source), "built by {builder}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    // --- 邊界補充 ---

    #[test]
    fn hash_of_no_mods_is_the_fnv_offset_basis() {
        assert_eq!(hash_mod_names(b""), 0xcbf2_9ce4_8422_2325);
        assert_ne!(hash_mod_names(b"a"), hash_mod_names(b"b"));
    }

    #[test]
    fn release_trimming_handles_missing_and_short_versions() {
        assert_eq!(trim_to_release(&json!({ "game": null })), json!({ "game": null }));
        assert_eq!(trim_to_release(&json!({ "game": "1" })), json!({ "game": "1" }));
        assert_eq!(trim_to_release(&json!({ "game": "1.62" })), json!({ "game": "1.62" }));
        assert!(same_source(&json!({ "game": "1.62.3.2" }), &json!({ "game": "1.62.9.9" })));
        assert!(!same_source(&json!({ "game": "1.62.3.2" }), &json!({ "game": "1.63.0.1" })));
    }

    #[test]
    fn left_out_only_window_rejects_future_and_empty() {
        assert!(!differs_only_by_left_out(46, 45, &[15]));
        assert!(differs_only_by_left_out(44, 45, &[45]));
        assert!(!differs_only_by_left_out(44, 45, &[]));
    }

    #[test]
    fn stamp_and_left_out_of_missing_paths_are_empty() {
        let missing = std::env::temp_dir().join(format!("yestplay-map-missing-{}", std::process::id()));
        assert_eq!(file_stamp(&missing), (0, 0));
        assert!(left_out(&missing).is_empty());
    }
}
