//! 玩家的存檔（遊戲「文件」資料夾內的，以及 Steam Cloud 的），
//! 以及每個存檔所玩的地圖與模組（按其載入次序）：每個模組的檔案
//! 在哪裡（資料夾、zip，或遊戲自家的 `.scs` 封存檔），
//! 和它為地圖帶來甚麼。這裡只讀不寫。
//!
//! 一個模組是否屬於地圖模組，看其內容而非自述：地圖的區塊
//! （`map/<名稱>/sec*.base`）會改變道路，無論是它自家獨立地圖的
//! （如 `hvtmap`，存檔以它取代基礎遊戲地圖），還是基礎遊戲地圖的
//! （`europe`，如 ProMods、道路連接與修正）；地圖繪製所依據的定義
//! （城市、國家、公司、道路外觀、預製件）則改變地圖的名稱與地點。
//! 模組在清單中自述的類別（`map`、`truck` 等）保留作顯示之用，
//! 有些模組甚麼都不寫。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use yestplay_mapdata::archive::Archive;
use yestplay_mapdata::save;
use yestplay_mapdata::sii::Unit;

use crate::game::{Game, Kind};

/// 玩家的一個存檔。會序列化交給地圖建置程序使用。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Profile {
    /// 遊戲中顯示的名稱。
    pub name: String,
    pub dir: PathBuf,
    /// 是否由 Steam Cloud 保存。
    pub cloud: bool,
    /// 最後儲存的時間（從未儲存時為 `None`）。
    pub last_saved: Option<SystemTime>,
    /// 所玩的地圖（其 `map_path`）：`europe` 等基礎地圖，
    /// 或某個獨立地圖模組的地圖。
    pub map: String,
    /// 所用的模組，按存檔所列的載入次序：由遊戲模組管理器的
    /// 最底層往上，後者覆蓋前者。
    pub mods: Vec<Mod>,
}

/// 存檔所用的一個模組。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Mod {
    /// 存檔中對它的稱呼：檔案名稱，或 `mod_workshop_package.<編號>`。
    pub package: String,
    /// 遊戲中顯示的名稱。
    pub name: String,
    /// 其檔案：一個封存檔或待掛載的資料夾（找不到時為 `None`）。
    pub files: Option<PathBuf>,
    /// 它自述的類別（清單的 `category[]`，如 `map`、`truck`、`trailer`），若有寫。
    pub categories: Vec<String>,
    /// 它自述的作者（清單的 `author`），若有寫。
    pub author: Option<String>,
    /// 它為地圖帶來甚麼。
    pub map: MapContent,
    /// 讀不到的原因，若讀不到。
    pub problem: Option<String>,
}

/// 一個模組為地圖帶來的內容。
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MapContent {
    /// 它帶有區塊的地圖：自家的（如 `hvtmap`）或基礎遊戲的（如 `europe`）。
    pub sectors: Vec<String>,
    /// 它帶有地圖繪製所依據的定義（城市、國家、公司、道路外觀、預製件）。
    pub definitions: bool,
    /// 它所載內容無法列出（封存檔隱藏了資料夾，如 ProMods 的模型與素材）：
    /// 可能載有地圖繪製所需的檔案（路口模型便放在那裡），
    /// 因此視為與地圖有關。
    pub hidden: bool,
}

impl Mod {
    /// 它是否與地圖 `map`（某存檔所玩的）有關：帶有該地圖的區塊，
    /// 或帶有任何地圖都依據的定義，或內容被隱藏（可能載有路口模型）。
    pub fn affects_map(&self, map: &str) -> bool {
        let has_sectors_of_map = self.map.sectors.iter().any(|sector_map| sector_map == map);
        has_sectors_of_map || self.map.definitions || self.map.hidden
    }

    /// 玩家會否稱它為地圖模組：帶有某幅地圖的區塊，或自述為地圖類別。
    pub fn is_map_mod(&self) -> bool {
        let declares_map = self.categories.iter().any(|category| category == "map");
        !self.map.sectors.is_empty() || declares_map
    }

    /// 它是否 HVT 的地圖（不予支援）：名稱屬 Road to Heavy 一系
    /// （見 [`is_hvt_map`]），或清單自述作者為 HVT
    /// （`author: "Heavy Vehicles Turkey"`）的任何地圖模組
    /// （帶區塊或自述 `map` 類別），不論叫甚麼名字——他們的地圖
    /// 有其他版本與名稱，有些改的是基礎遊戲地圖。
    /// 他們的其他模組（如巴士）不改地圖，予以容許。
    pub fn is_hvt_map(&self) -> bool {
        let made_by_hvt = self
            .author
            .as_deref()
            .is_some_and(|author| author.to_lowercase().contains("heavy vehicles turkey"));
        let named_as_hvt_map = is_hvt_map(&format!("{}|{}", self.package, self.name));
        named_as_hvt_map || (made_by_hvt && self.is_map_mod())
    }
}

/// 存檔所列的一個模組（`<package>|<名稱>`）是否以名稱論屬 HVT 的地圖
/// Road to Heavy：包括其分部（如
/// `EA_HVT_RTH_V1.3_Part1|Road to Heavy (v1.3) - Part 1`）、
/// 附加件與授權檔案（它們的清單被鎖住，無法由內容判斷）。
/// 另見 [`Mod::is_hvt_map`]。
pub fn is_hvt_map(listed: &str) -> bool {
    let lowered = listed.to_lowercase();
    ["road to heavy", "hvt_rth"].iter().any(|marker| lowered.contains(marker))
}

impl Profile {
    /// 遊戲 `kind` 的新玩家所建的存檔模樣：基礎地圖、沒有模組。
    /// 玩家尚無存檔時（首次運行）預先建置的正是這幅地圖，
    /// 待其建立存檔便可使用。
    pub fn new_player(kind: Kind) -> Self {
        Self {
            name: String::new(),
            dir: PathBuf::new(),
            cloud: false,
            last_saved: None,
            map: kind.base_map().into(),
            mods: vec![],
        }
    }

    /// 它所玩的是否 HVT 的地圖（不予支援）。
    pub fn plays_hvt_map(&self) -> bool {
        self.mods.iter().any(Mod::is_hvt_map)
    }

    /// 與它所玩地圖有關的模組，按載入次序：其地圖建置的依據
    /// （連同遊戲與 DLC），也是地圖有變時要重建的原因。
    pub fn map_mods(&self) -> impl Iterator<Item = &Mod> {
        self.mods.iter().filter(|candidate| candidate.affects_map(&self.map))
    }
}

/// 遊戲 `kind` 的存檔所玩的地圖，從其 `map_path` 讀出
/// （`/map/hvtmap.mbd` 讀作 `hvtmap`）；沒有時用基礎地圖
/// （`europe`、`usa`）。
pub fn map_of(map_path: Option<&str>, kind: Kind) -> String {
    let named_map = map_path.and_then(|path| {
        let inner = path.trim().strip_prefix("/map/")?.strip_suffix(".mbd")?;
        if inner.is_empty() || inner.contains('/') {
            None
        } else {
            Some(inner.to_owned())
        }
    });
    named_map.unwrap_or_else(|| kind.base_map().to_owned())
}

/// 存檔可能所在的每一處及其是否屬雲端：遊戲「文件」內的 `profiles`
/// 與 `steam_profiles`，以及已登入 Steam 帳戶的雲端位置
/// （其他帳戶的存檔不屬於遊戲）。
fn profile_roots(kind: Kind, game_documents: &Path, steam_user: Option<&Path>) -> Vec<(PathBuf, bool)> {
    let mut roots = vec![
        (game_documents.join("profiles"), false),
        (game_documents.join("steam_profiles"), true),
    ];
    if let Some(user) = steam_user {
        roots.push((cloud_profiles(kind, user), true));
    }
    roots
}

/// 列出一個資料夾的項目；資料夾不存在或個別項目讀不到時略過該項。
fn directory_entries(folder: &Path) -> impl Iterator<Item = std::fs::DirEntry> {
    std::fs::read_dir(folder).into_iter().flatten().flatten()
}

/// 遊戲 `kind` 的每個存檔：來自其「文件」資料夾（`game_documents`）
/// 與已登入 Steam 帳戶的雲端位置（`steam_user`），最後儲存者排在最前；
/// 每個存檔的模組按 `game`（其工作坊資料夾與版本）及「文件」內的
/// `mod` 資料夾尋找。
pub fn find(kind: Kind, game_documents: &Path, steam_user: Option<&Path>, game: Option<&Game>) -> Vec<Profile> {
    let mod_folder = game_documents.join("mod");
    let mut profiles: Vec<Profile> = Vec::new();
    for (root, cloud) in profile_roots(kind, game_documents, steam_user) {
        for entry in directory_entries(&root) {
            if let Some(profile) = load_profile(kind, &entry.path(), cloud, game, &mod_folder) {
                profiles.push(profile);
            }
        }
    }
    profiles.sort_by_key(|profile| std::cmp::Reverse(profile.last_saved));
    profiles
}

/// 遊戲 `kind` 每個存檔的 `profile.sii`：自家的、Steam 的，
/// 以及已登入帳戶雲端的，排序後交回。存檔啟用哪些模組由此讀出，
/// 改動其中一個檔案即改動該存檔的模組組合。
pub fn profile_files(kind: Kind, game_documents: &Path, steam_user: Option<&Path>) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = Vec::new();
    for (root, _) in profile_roots(kind, game_documents, steam_user) {
        for entry in directory_entries(&root) {
            let file = entry.path().join("profile.sii");
            if file.is_file() {
                files.push(file);
            }
        }
    }
    files.sort();
    files
}

/// Steam Cloud 為一個 Steam 帳戶（`user`，其在 Steam `userdata` 內的
/// 資料夾）保存遊戲 `kind` 存檔的位置。
pub fn cloud_profiles(kind: Kind, user: &Path) -> PathBuf {
    user.join(kind.steam_app()).join("remote").join("profiles")
}

/// 每個存檔所啟用模組的檔案，按其所列次序（後者覆蓋前者）；
/// 找不到的模組不列入。
pub fn active_mod_files(
    kind: Kind,
    game_documents: &Path,
    steam_user: Option<&Path>,
    game: Option<&Game>,
) -> Vec<Vec<PathBuf>> {
    let mut per_profile: Vec<Vec<PathBuf>> = Vec::new();
    for profile in find(kind, game_documents, steam_user, game) {
        let mut files: Vec<PathBuf> = Vec::new();
        for active in profile.mods {
            if let Some(path) = active.files {
                files.push(path);
            }
        }
        per_profile.push(files);
    }
    per_profile
}

/// 讀取一個存檔資料夾；讀不到其 `profile.sii` 或定不出名稱時為 `None`。
fn load_profile(kind: Kind, dir: &Path, cloud: bool, game: Option<&Game>, mod_dir: &Path) -> Option<Profile> {
    let units = parse_sii_file(&dir.join("profile.sii"))?;
    let user_unit = units.iter().find(|unit| unit.class == "user_profile");
    let name = match user_unit.and_then(|unit| unit.get("profile_name")) {
        Some(stated) => stated.to_owned(),
        None => name_from_folder(dir.file_name()?.to_str()?)?,
    };
    let mut mods: Vec<Mod> = Vec::new();
    for listed in save::active_mods(&units) {
        mods.push(find_mod(kind, &listed, game, mod_dir));
    }
    let map = map_of(user_unit.and_then(|unit| unit.get("map_path")), kind);
    Some(Profile { name, dir: dir.to_path_buf(), cloud, last_saved: newest_save_time(dir), map, mods })
}

/// 讀取並解析一個 SII 檔案的全部單元；讀不到或解析失敗時為 `None`。
fn parse_sii_file(path: &Path) -> Option<Vec<Unit>> {
    let bytes = std::fs::read(path).ok()?;
    save::read(&bytes).ok()
}

/// 存檔名稱在其資料夾名稱中的寫法：名稱的 UTF-8 位元組以十六進位寫出
/// （例如 `485654202D2053617665`）。
pub fn name_from_folder(folder: &str) -> Option<String> {
    if folder.is_empty() || folder.len() % 2 != 0 {
        return None;
    }
    let mut bytes: Vec<u8> = Vec::with_capacity(folder.len() / 2);
    let mut offset = 0;
    while offset < folder.len() {
        let pair = folder.get(offset..offset + 2)?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
        offset += 2;
    }
    String::from_utf8(bytes).ok()
}

/// 遊戲已載入（或最後載入）的存檔名稱，按遊戲日誌所載
/// （`New profile selected: 'Eren'`，在遊戲「文件」資料夾的
/// `game.log.txt`，遊戲每次啟動重寫）。存檔載入時日誌便有記載；
/// 儲存則可能遲遲未有（多年未玩的存檔沒有較新的儲存時間）。
/// 日誌沒有記載時為 `None`。
pub fn selected(documents: &Path) -> Option<String> {
    let log_bytes = std::fs::read(documents.join("game.log.txt")).ok()?;
    selected_name_in_log(&String::from_utf8_lossy(&log_bytes))
}

/// 在日誌原文中找最後一次選定存檔的記載。
fn selected_name_in_log(log: &str) -> Option<String> {
    const MARKER: &str = "New profile selected: '";
    for line in log.lines().rev() {
        let Some((_, after_marker)) = line.trim_end().split_once(MARKER) else { continue };
        if let Some(name) = after_marker.strip_suffix('\'') {
            return Some(name.to_owned());
        }
    }
    None
}

/// 一個存檔的任何儲存槽最後寫入的時間。
fn newest_save_time(dir: &Path) -> Option<SystemTime> {
    let mut newest: Option<SystemTime> = None;
    for slot in directory_entries(&dir.join("save")) {
        let Ok(modified) = std::fs::metadata(slot.path().join("game.sii")).and_then(|info| info.modified())
        else {
            continue;
        };
        if newest.is_none_or(|best| modified > best) {
            newest = Some(modified);
        }
    }
    newest
}

/// 一個尚待填寫內容的模組記錄，只有存檔所列的稱呼與名稱。
fn blank_mod(package: &str, name: &str) -> Mod {
    Mod {
        package: package.to_owned(),
        name: name.to_owned(),
        files: None,
        categories: Vec::new(),
        author: None,
        map: MapContent::default(),
        problem: None,
    }
}

/// 存檔所列的一個模組（`<package>|<顯示名稱>`）：其檔案在「文件」的
/// `mod` 資料夾或遊戲的工作坊資料夾內，並連同它帶有的地圖內容。
pub fn find_mod(kind: Kind, listed: &str, game: Option<&Game>, mod_dir: &Path) -> Mod {
    let (package, name) = match listed.split_once('|') {
        Some((package, name)) => (package, name),
        None => (listed, listed),
    };
    let mut record = blank_mod(package, name);
    match locate_mod_files(package, game, mod_dir) {
        Some(files) => inspect_mod_files(kind, record, files),
        None => {
            record.problem = Some("not found".into());
            record
        }
    }
}

/// 按存檔所列的稱呼尋找模組檔案：工作坊模組在其工作坊項目內，
/// 其餘在 `mod` 資料夾內依次試 `.scs`、`.zip` 與同名資料夾。
fn locate_mod_files(package: &str, game: Option<&Game>, mod_dir: &Path) -> Option<PathBuf> {
    if let Some(item_id) = workshop_id(package) {
        let item_folder = game.and_then(Game::workshop)?.join(item_id.to_string());
        let game_version = game.and_then(|installed| installed.version);
        return workshop_package_path(&item_folder, game_version);
    }
    let candidates = [
        mod_dir.join(format!("{package}.scs")),
        mod_dir.join(format!("{package}.zip")),
        mod_dir.join(package),
    ];
    candidates.into_iter().find(|path| path.exists())
}

/// 由檔案（封存檔或資料夾）讀出遊戲 `kind` 的一個模組，稱呼為
/// `package`、名稱為 `name`：它自述的類別與作者，
/// 以及它為地圖帶來的內容。TruckersMP 的模組包以此方式讀取。
pub fn mod_from_files(kind: Kind, package: &str, name: &str, files: &Path) -> Mod {
    inspect_mod_files(kind, blank_mod(package, name), files.to_path_buf())
}

/// 打開模組檔案並填入記錄；打不開時記下原因，檔案位置照樣保留。
fn inspect_mod_files(kind: Kind, mut record: Mod, files: PathBuf) -> Mod {
    match ModContents::open_at(&files) {
        Ok(opened) => {
            record.categories = opened.manifest_categories();
            record.author = opened.manifest_author();
            record.map = opened.scan_map_content(kind);
        }
        Err(problem) => record.problem = Some(problem),
    }
    record.files = Some(files);
    record
}

/// 已安裝給遊戲的模組，不論存檔有否啟用，以能辨認它的字樣列出：
/// 在「文件」`mod` 資料夾內的以檔案（或資料夾）名稱連同清單名稱，
/// 工作坊項目則以其清單名稱（檔案按 `game` 的版本選取）。
pub fn installed(game_documents: &Path, game: Option<&Game>) -> Vec<String> {
    let mut named: Vec<String> = Vec::new();
    for (files, in_mod_folder) in installed_files(game_documents, game) {
        let shown_name = ModContents::open_at(&files).ok().and_then(|opened| opened.manifest_display_name());
        let file_name = if in_mod_folder {
            files.file_stem().and_then(|stem| stem.to_str()).map(str::to_owned)
        } else {
            None
        };
        let mut parts: Vec<String> = Vec::new();
        if let Some(part) = file_name {
            parts.push(part);
        }
        if let Some(part) = shown_name {
            parts.push(part);
        }
        if !parts.is_empty() {
            named.push(parts.join(" "));
        }
    }
    named
}

/// 已安裝模組的檔案（每項一個封存檔或資料夾），不論存檔有否啟用：
/// 「文件」`mod` 資料夾內的每一項（並標明出處），
/// 以及每個工作坊項目按 `game` 版本選取的檔案。
pub fn installed_files(game_documents: &Path, game: Option<&Game>) -> Vec<(PathBuf, bool)> {
    let mut found: Vec<(PathBuf, bool)> = Vec::new();
    for entry in directory_entries(&game_documents.join("mod")) {
        let path = entry.path();
        let is_archive = path.extension().is_some_and(|extension| extension == "scs" || extension == "zip");
        if is_archive || path.is_dir() {
            found.push((path, true));
        }
    }
    if let Some(workshop_folder) = game.and_then(Game::workshop) {
        let game_version = game.and_then(|installed| installed.version);
        for item in directory_entries(&workshop_folder) {
            if let Some(path) = workshop_package_path(&item.path(), game_version) {
                found.push((path, false));
            }
        }
    }
    found
}

/// 工作坊模組的項目編號，從其稱呼讀出
/// （`mod_workshop_package.00000000ABCDEF01`）。
pub fn workshop_id(package: &str) -> Option<u64> {
    let hex_digits = package.strip_prefix("mod_workshop_package.")?;
    u64::from_str_radix(hex_digits, 16).ok()
}

/// 一個工作坊項目應掛載甚麼，配合遊戲版本 `version`：
/// 其 `versions.sii` 為該版本指定的包，否則適用任何版本的包
/// （`universal`、`latest` 等），形式可以是資料夾或封存檔
/// （`sound.scs`、`latest.zip`）；沒有該檔案的項目以其資料夾本身掛載。
fn workshop_package_path(item: &Path, version: Option<crate::game::Version>) -> Option<PathBuf> {
    let Some(units) = parse_sii_file(&item.join("versions.sii")) else {
        return if item.is_dir() { Some(item.to_path_buf()) } else { None };
    };
    let packages = packages_by_version(&units);
    let mut chosen: Option<&str> = None;
    if let Some(game_version) = version {
        for (package, versions) in &packages {
            if versions.iter().any(|pattern| game_version.matches(pattern)) {
                chosen = Some(package.as_str());
                break;
            }
        }
    }
    if chosen.is_none() {
        for (package, versions) in &packages {
            if versions.is_empty() {
                chosen = Some(package.as_str());
                break;
            }
        }
    }
    let package = chosen?;
    let candidates = [
        item.join(package),
        item.join(format!("{package}.scs")),
        item.join(format!("{package}.zip")),
    ];
    candidates.into_iter().find(|path| path.exists())
}

/// 一個工作坊項目的各個包（來自 `versions.sii`）：每個包的資料夾名稱
/// 與它適用的遊戲版本（沒有列出版本者適用任何版本，即其通用包）。
pub fn packages_by_version(units: &[Unit]) -> Vec<(String, Vec<String>)> {
    let mut packages: Vec<(String, Vec<String>)> = Vec::new();
    for unit in units.iter().filter(|unit| unit.class == "package_version_info") {
        let Some(package_name) = unit.get("package_name") else { continue };
        let versions: Vec<String> = unit.all("compatible_versions").map(str::to_owned).collect();
        packages.push((package_name.to_owned(), versions));
    }
    packages
}

/// 一個模組的檔案，打開以便查看：遊戲自家的封存檔或 zip，
/// 或一個普通資料夾。
enum ModContents {
    Packed(Archive),
    Loose(PathBuf),
}

/// 地圖繪製所依據的定義種類：在 `def/` 內的
/// （`city.sii`、`city.<模組>.sii` 等）與 `def/world/` 內的。
const DEF_KINDS_IN_DEF: [&str; 3] = ["city", "country", "company"];
const DEF_KINDS_IN_DEF_WORLD: [&str; 4] = ["road_look", "prefab", "terrain_material", "terrain_profile"];

/// 一組檔案名稱中，是否有屬於 `kinds` 之一的定義檔
/// （`<種類>.….sii`）。
fn has_definition_files(file_names: &[String], kinds: &[&str]) -> bool {
    for file_name in file_names {
        if !file_name.ends_with(".sii") {
            continue;
        }
        for kind in kinds {
            if file_name.starts_with(&format!("{kind}.")) {
                return true;
            }
        }
    }
    false
}

impl ModContents {
    fn open_at(files: &Path) -> Result<Self, String> {
        if files.is_dir() {
            Ok(Self::Loose(files.to_path_buf()))
        } else {
            Archive::open(files).map(Self::Packed).map_err(|error| error.to_string())
        }
    }

    fn read_entry(&self, path: &str) -> Option<Vec<u8>> {
        match self {
            Self::Packed(archive) => archive.read(path).ok()?,
            Self::Loose(root) => std::fs::read(root.join(path)).ok(),
        }
    }

    /// 一個資料夾之下的子資料夾與檔案（資料夾不存在，
    /// 或其清單被隱藏時，兩者皆空）。
    fn list_folder(&self, path: &str) -> (Vec<String>, Vec<String>) {
        match self {
            Self::Packed(archive) => match archive.list(path).ok().flatten() {
                Some(listing) => (listing.dirs, listing.files),
                None => (Vec::new(), Vec::new()),
            },
            Self::Loose(root) => {
                let mut dirs: Vec<String> = Vec::new();
                let mut files: Vec<String> = Vec::new();
                for entry in directory_entries(&root.join(path)) {
                    let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
                    if entry.path().is_dir() {
                        dirs.push(name);
                    } else {
                        files.push(name);
                    }
                }
                dirs.sort();
                files.sort();
                (dirs, files)
            }
        }
    }

    /// 其清單（`manifest.sii`）的全部單元；沒有清單或解析失敗時為 `None`。
    fn manifest_units(&self) -> Option<Vec<Unit>> {
        let bytes = self.read_entry("manifest.sii")?;
        save::read(&bytes).ok()
    }

    /// 清單中第一個 `mod_package` 單元的某個欄位。
    fn manifest_field(&self, field: &str) -> Option<String> {
        let units = self.manifest_units()?;
        let package_unit = units.iter().find(|unit| unit.class == "mod_package")?;
        package_unit.get(field).map(str::to_owned)
    }

    /// 清單所給的顯示名稱（`display_name`）。
    fn manifest_display_name(&self) -> Option<String> {
        self.manifest_field("display_name")
    }

    /// 清單自述的作者（`author`）。
    fn manifest_author(&self) -> Option<String> {
        self.manifest_field("author")
    }

    /// 清單自述的類別，跨所有 `mod_package` 單元收集。
    fn manifest_categories(&self) -> Vec<String> {
        let Some(units) = self.manifest_units() else { return Vec::new() };
        let mut categories: Vec<String> = Vec::new();
        for unit in units.iter().filter(|unit| unit.class == "mod_package") {
            for category in unit.all("category") {
                categories.push(category.to_owned());
            }
        }
        categories
    }

    fn scan_map_content(&self, kind: Kind) -> MapContent {
        let (mut map_names, _) = self.list_folder("map");
        // 封存檔可能列出基礎地圖的區塊，卻不列出 `map` 本身
        // （TruckersMP 的 HQ 包便是如此），此時補上基礎地圖再查。
        if map_names.is_empty() {
            map_names.push(kind.base_map().to_owned());
        }
        let mut sectors: Vec<String> = Vec::new();
        for map_name in map_names {
            let (_, files_inside) = self.list_folder(&format!("map/{map_name}"));
            if files_inside.iter().any(|file| file.ends_with(".base")) {
                sectors.push(map_name);
            }
        }
        let definitions = has_definition_files(&self.list_folder("def").1, &DEF_KINDS_IN_DEF)
            || has_definition_files(&self.list_folder("def/world").1, &DEF_KINDS_IN_DEF_WORLD);
        // 根目錄列不出任何資料夾的封存檔隱藏了其內容
        // （普通資料夾與 zip 總會列出自己的）：它可能載有地圖的模型
        // （ProMods 的正是如此），除非清單自述了類別而其中沒有地圖
        // （例如一輛貨車，其根目錄同樣列不出東西）。
        let categories = self.manifest_categories();
        let declares_non_map_only = !categories.is_empty()
            && !categories.iter().any(|category| category.eq_ignore_ascii_case("map"));
        let hidden = matches!(self, Self::Packed(_)) && self.list_folder("").0.is_empty() && !declares_non_map_only;
        MapContent { sectors, definitions, hidden }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 這部電腦上為其遊戲安裝的模組（「文件」的 `mod` 與工作坊），印出。
    #[test]
    #[ignore = "reads this PC's game folders"]
    fn lists_the_mods_installed_here() {
        let documents = crate::places::game_documents(Kind::Ets2).expect("the game's Documents folder");
        let game = crate::places::steam()
            .into_iter()
            .flat_map(|steam| crate::places::steam_libraries(&steam))
            .map(|library| library.join("steamapps").join("common").join("Euro Truck Simulator 2"))
            .find_map(|dir| Game::recognise(&dir));
        for named in installed(&documents, game.as_ref()) {
            println!("{named}");
        }
    }

    /// 這部電腦上的存檔，逐個印出是否玩 HVT 的地圖、哪些模組屬 HVT。
    #[test]
    #[ignore = "reads this PC's game folders"]
    fn tells_which_profiles_here_play_a_map_by_hvt() {
        let documents = crate::places::game_documents(Kind::Ets2).expect("the game's Documents folder");
        let user = crate::places::steam_user();
        let game = crate::game::find(Kind::Ets2).into_iter().next();
        for profile in find(Kind::Ets2, &documents, user.as_deref(), game.as_ref()) {
            println!("{}: hvt map {}", profile.name, profile.plays_hvt_map());
            for m in profile
                .mods
                .iter()
                .filter(|m| m.author.as_deref().is_some_and(|a| a.contains("Heavy")) || m.is_hvt_map())
            {
                println!(
                    "  {} | {:?} | sectors {:?} | {:?} -> {}",
                    m.name,
                    m.author,
                    m.map.sectors,
                    m.categories,
                    m.is_hvt_map()
                );
            }
        }
    }

    #[test]
    fn knows_hvts_map_from_their_other_mods() {
        assert!(is_hvt_map("EA_HVT_RTH_V1.3_Part1|Road to Heavy (v1.3) - Part 1"));
        assert!(is_hvt_map("EA_HVT_RTH_V1.3_Realistic_Lights_Addon|Realistic Lights (Addon) for Road to Heavy"));
        assert!(is_hvt_map("mod_workshop_package.00000000ABCDEF01|Road To Heavy v1.4"));
        // 他們的巴士不改地圖；其他模組亦然。
        assert!(!is_hvt_map("HVT_Gen3_BASE|HVT - MAN Lion's Coach 3rd Gen (BASE)"));
        assert!(!is_hvt_map("mod_workshop_package.00000000ADCFB054|tree_improved_4k"));
    }

    #[test]
    fn knows_any_map_mod_hvt_made_whatever_its_name() {
        let by = |author: &str, name: &str, sectors: &[&str], categories: &[&str]| Mod {
            package: name.into(),
            name: name.into(),
            files: None,
            categories: categories.iter().map(|c| (*c).to_owned()).collect(),
            author: Some(author.into()),
            map: MapContent {
                sectors: sectors.iter().map(|s| (*s).to_owned()).collect(),
                definitions: true,
                hidden: false,
            },
            problem: None,
        };
        // 他們以另一名稱推出的地圖，改的是基礎遊戲地圖。
        assert!(by("Heavy Vehicles Turkey", "Türkiye Haritası", &["europe"], &[]).is_hvt_map());
        assert!(by("Heavy Vehicles Turkey / HVT", "Some map", &[], &["map"]).is_hvt_map());
        // 他們的巴士：沒有地圖。
        assert!(!by("Heavy Vehicles Turkey", "HVT - MAN Lion's Coach 3rd Gen (BASE)", &[], &["truck"]).is_hvt_map());
        // 別人的地圖。
        assert!(!by("Mandelsoft", "ProMods", &["europe"], &["map"]).is_hvt_map());
    }

    #[test]
    fn names_a_profile_from_its_folder() {
        assert_eq!(name_from_folder("485654202D2053617665").as_deref(), Some("HVT - Save"));
        assert_eq!(name_from_folder("C384"), Some("Ä".into()));
        assert_eq!(name_from_folder("4"), None);
        assert_eq!(name_from_folder("zz"), None);
        // 空字串與不完整的 UTF-8 都不成立；小寫十六進位同樣可讀。
        assert_eq!(name_from_folder(""), None);
        assert_eq!(name_from_folder("c384").as_deref(), Some("Ä"));
        assert_eq!(name_from_folder("C3"), None);
    }

    #[test]
    fn reads_a_workshop_items_id() {
        assert_eq!(workshop_id("mod_workshop_package.00000000449D50B1"), Some(1_151_160_497));
        assert_eq!(workshop_id("Jaspers_DAF_2021_v1.2"), None);
        assert_eq!(workshop_id("mod_workshop_package."), None);
        assert_eq!(workshop_id("mod_workshop_package.xyz"), None);
    }

    #[test]
    fn picks_a_workshop_items_package_for_the_game_version() {
        let units = yestplay_mapdata::sii::parse(
            "SiiNunit\n{\npackage_version_info : .144.content {\n package_name: \"144_content\"\n compatible_versions[]: \"1.44.*\"\n}\npackage_version_info : .universal {\n package_name: \"universal\"\n}\n}",
        );
        let packages = packages_by_version(&units);
        assert_eq!(packages, vec![("144_content".into(), vec!["1.44.*".into()]), ("universal".into(), vec![])]);
    }

    #[test]
    fn knows_the_map_a_profile_plays() {
        assert_eq!(map_of(Some("/map/hvtmap.mbd"), Kind::Ets2), "hvtmap");
        assert_eq!(map_of(Some("/map/europe.mbd"), Kind::Ets2), "europe");
        assert_eq!(map_of(None, Kind::Ets2), "europe");
        assert_eq!(map_of(Some("/somewhere/else.txt"), Kind::Ets2), "europe");
        // ATS 的基礎地圖。
        assert_eq!(map_of(None, Kind::Ats), "usa");
        assert_eq!(map_of(Some("/map/usa.mbd"), Kind::Ats), "usa");
        // 空地圖名、帶路徑分隔的地圖名、以及前後空白的處理。
        assert_eq!(map_of(Some("/map/.mbd"), Kind::Ets2), "europe");
        assert_eq!(map_of(Some("/map/a/b.mbd"), Kind::Ets2), "europe");
        assert_eq!(map_of(Some("  /map/hvtmap.mbd  "), Kind::Ets2), "hvtmap");
    }

    /// 一個載有 `files`（路徑、內容）的模組資料夾。
    fn mod_folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yestplay-setup-{name}-{}", std::process::id()));
        for (path, contents) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        dir
    }

    #[test]
    fn tells_map_mods_from_others_by_what_is_in_them() {
        let manifest = |category: &str| {
            format!("SiiNunit\n{{\nmod_package : .package_name {{\n category[]: \"{category}\"\n}}\n}}\n")
        };
        // 獨立地圖：自家地圖的區塊，以及其城市定義。
        let standalone =
            mod_folder("standalone", &[("map/mymap/sec+0000+0000.base", "x"), ("def/city.mymap.sii", "x")]);
        // 改動基礎地圖（如 ProMods 或道路連接），對自身不作自述。
        let extension = mod_folder("extension", &[("map/europe/sec-0001+0002.base", "x")]);
        // 只有地圖定義（地圖的另一部分）。
        let definitions = mod_folder("definitions", &[("def/world/prefab.mymap.sii", "x")]);
        // 一輛貨車，並如此自述。
        let truck_manifest = manifest("truck");
        let truck = mod_folder("truck", &[("manifest.sii", &truck_manifest), ("vehicle/truck/x.sii", "x")]);
        let found =
            |dir: &Path| find_mod(Kind::Ets2, dir.file_name().unwrap().to_str().unwrap(), None, dir.parent().unwrap());

        let standalone_mod = found(&standalone);
        assert_eq!(standalone_mod.map, MapContent { sectors: vec!["mymap".into()], definitions: true, hidden: false });
        assert!(standalone_mod.is_map_mod() && standalone_mod.affects_map("mymap"));
        let extension_mod = found(&extension);
        assert!(
            extension_mod.is_map_mod() && extension_mod.affects_map("europe") && !extension_mod.affects_map("mymap")
        );
        let definitions_mod = found(&definitions);
        assert!(!definitions_mod.is_map_mod() && definitions_mod.affects_map("europe"));
        let truck_mod = found(&truck);
        assert_eq!(truck_mod.categories, ["truck"]);
        assert!(!truck_mod.is_map_mod() && !truck_mod.affects_map("europe"));
        for dir in [standalone, extension, definitions, truck] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_mod_that_isnt_there_says_so() {
        let found = find_mod(Kind::Ets2, "missing_mod|A missing mod", None, Path::new("Z:/no/such/folder"));
        assert_eq!((found.package.as_str(), found.name.as_str()), ("missing_mod", "A missing mod"));
        assert_eq!(found.problem.as_deref(), Some("not found"));
        // 沒有分隔符時，稱呼與名稱相同。
        let found = find_mod(Kind::Ets2, "missing_mod", None, Path::new("Z:/no/such/folder"));
        assert_eq!((found.package.as_str(), found.name.as_str()), ("missing_mod", "missing_mod"));
        assert_eq!(found.files, None);
    }

    #[test]
    fn tells_the_profile_the_game_selected_from_its_log() {
        let log = "00:00:40.610 : [fs] device mounted to mod pool.\r\n\
                   00:01:02.000 : New profile selected: 'W'\r\n\
                   00:02:34.591 : Requested profile is already current profile.\r\n\
                   00:02:34.628 : New profile selected: 'Eren'\r\n\
                   00:02:40.000 : [mods] something else\r\n";
        // 最後選定的一個；名稱內的引號完整保留。
        assert_eq!(selected_name_in_log(log).as_deref(), Some("Eren"));
        assert_eq!(selected_name_in_log("New profile selected: 'Ali's'").as_deref(), Some("Ali's"));
        assert_eq!(selected_name_in_log("00:00:01.000 : [sys] running"), None);
        // 最後一行記載不完整（沒有結尾引號）時，退回較早的完整記載。
        let log = "New profile selected: 'W'\nNew profile selected: 'Eren";
        assert_eq!(selected_name_in_log(log).as_deref(), Some("W"));
    }

    #[test]
    #[ignore = "reads this PC's game log"]
    fn tells_the_profile_selected_on_this_pc() {
        let documents = crate::places::game_documents(Kind::Ets2).expect("the game's Documents folder");
        println!("selected: {:?}", selected(&documents));
    }

    /// 真實環境：這部電腦上的每個存檔與其模組。
    /// `cargo test -p yestplay-setup -- --ignored --nocapture`
    #[test]
    #[ignore = "looks at the PC's profiles"]
    fn finds_the_profiles_on_this_pc() {
        let game = crate::game::find(Kind::Ets2).into_iter().next();
        let documents = crate::places::game_documents(Kind::Ets2).unwrap();
        let user = crate::places::steam_user();
        for profile in find(Kind::Ets2, &documents, user.as_deref(), game.as_ref()) {
            println!("{} (plays {}, cloud {}, {} mods)", profile.name, profile.map, profile.cloud, profile.mods.len());
            for m in profile.mods.iter().filter(|m| m.is_map_mod() || m.affects_map(&profile.map)) {
                let role = if m.affects_map(&profile.map) { "matters to its map" } else { "a map mod, not of its map" };
                println!(
                    "  {} ({role}; sectors of {:?}, definitions {}, says {:?})",
                    m.name, m.map.sectors, m.map.definitions, m.categories
                );
            }
            for m in profile.mods.iter().filter(|m| m.problem.is_some()) {
                println!("  {} [{}]: {}", m.name, m.package, m.problem.as_deref().unwrap_or(""));
            }
        }
    }
}
