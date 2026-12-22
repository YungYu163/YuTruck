//! 尋找遊戲本身：這部電腦上《歐洲卡車模擬 2》與《美國卡車模擬》的每一處安裝
//! （Steam 各遊戲庫內的，以及 Windows 已安裝清單所載的其他來源），
//! 連同其版本（取自執行檔）與 DLC。兩款遊戲共用同一套處理：
//! 在一款遊戲做得到的事，另一款同樣做得到。

use std::fmt;
use std::path::{Path, PathBuf};

use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
};
use windows::Win32::System::Diagnostics::ToolHelp::PROCESSENTRY32W;
use windows::core::{HSTRING, w};

use crate::{places, vdf};

/// SCS 的哪一款卡車遊戲：兩者共用引擎、插件介面與檔案格式，
/// 分別只在名稱、所在位置與地圖。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Ets2,
    Ats,
}

/// 一款遊戲的固定資料，集中一處查表，避免各方法重複配對。
struct GameFacts {
    /// 資料夾名稱（「文件」內、Steam 遊戲庫內，及 Windows 程式清單所用）。
    folder_name: &'static str,
    /// Steam 應用編號（清單檔、工作坊資料夾、雲端存檔與啟動選項都靠它）。
    steam_app_id: &'static str,
    /// 執行檔在安裝資料夾內的相對路徑。
    executable_path: &'static str,
    /// 程序名稱，Windows 所見的寫法（TruckersMP 用戶端跑的是同一個）。
    process_file: &'static str,
    /// 插件介面中這款遊戲的編號字串。
    sdk_game_id: &'static str,
    /// 基礎地圖名稱（存檔的 `map_path` 形如 `/map/europe.mbd`）。
    base_map_name: &'static str,
    /// 插件介面遊戲時間所屬時區與 UTC 的分鐘差：遊戲時鐘等於該時間
    /// 加上貨車所在國家的時區、再減去此數（存檔開啟時區功能時）。
    /// ETS2 取中歐時區；ATS 取 -360。
    sdk_zone_minutes: i32,
    /// 已實際遊玩驗證過的遊戲版本樣式（見 [`Version::matches`]）。
    /// 未列出的版本未必不能用，只是未曾試過。
    verified_versions: &'static [&'static str],
}

const ETS2_FACTS: GameFacts = GameFacts {
    folder_name: "Euro Truck Simulator 2",
    steam_app_id: "227300",
    executable_path: "bin/win_x64/eurotrucks2.exe",
    process_file: "eurotrucks2.exe",
    sdk_game_id: "eut2",
    base_map_name: "europe",
    sdk_zone_minutes: 120,
    verified_versions: &["1.61.*", "1.62.*"],
};

const ATS_FACTS: GameFacts = GameFacts {
    folder_name: "American Truck Simulator",
    steam_app_id: "270880",
    executable_path: "bin/win_x64/amtrucks.exe",
    process_file: "amtrucks.exe",
    sdk_game_id: "ats",
    base_map_name: "usa",
    sdk_zone_minutes: -360,
    verified_versions: &["1.62.*"],
};

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Ets2, Kind::Ats];

    fn facts(self) -> &'static GameFacts {
        match self {
            Kind::Ets2 => &ETS2_FACTS,
            Kind::Ats => &ATS_FACTS,
        }
    }

    /// 名稱：同時是「文件」與 Steam 遊戲庫內的資料夾名，
    /// 以及 Windows 程式清單中的名稱。
    pub fn name(self) -> &'static str {
        self.facts().folder_name
    }

    /// Steam 應用編號。
    pub fn steam_app(self) -> &'static str {
        self.facts().steam_app_id
    }

    /// 執行檔在安裝資料夾內的相對路徑。
    pub fn executable(self) -> &'static str {
        self.facts().executable_path
    }

    /// 程序檔案名稱，Windows 所見的寫法。
    fn process_file_name(self) -> &'static str {
        self.facts().process_file
    }

    /// 插件介面中的遊戲編號字串。
    pub fn sdk_id(self) -> &'static str {
        self.facts().sdk_game_id
    }

    /// 基礎地圖名稱。
    pub fn base_map(self) -> &'static str {
        self.facts().base_map_name
    }

    /// 插件介面遊戲時間所屬時區與 UTC 的分鐘差。
    pub fn sdk_time_zone(self) -> i32 {
        self.facts().sdk_zone_minutes
    }

    /// 已實際遊玩驗證過的版本樣式。
    pub fn tested_versions(self) -> &'static [&'static str] {
        self.facts().verified_versions
    }

    /// 插件所報身處的遊戲是哪一款（若是這兩款之一）。
    pub fn of_bridge(number: u32) -> Option<Kind> {
        if number == yestplay_shared::GAME_ETS2 {
            Some(Kind::Ets2)
        } else if number == yestplay_shared::GAME_ATS {
            Some(Kind::Ats)
        } else {
            None
        }
    }

    /// Windows 程式清單中的一個程式是否就是這款遊戲
    /// （不是其試玩版，也不是另一款）。
    pub fn is_program(self, name: &str) -> bool {
        let lowered = name.to_lowercase();
        lowered.contains(&self.name().to_lowercase()) && !lowered.contains("demo")
    }

    /// 這款遊戲是否正在運行（任何一處安裝）。
    pub fn running(self) -> bool {
        any_process_running(&[self.process_file_name()])
    }
}

/// 一處遊戲安裝。會序列化交給地圖建置程序使用。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Game {
    pub kind: Kind,
    /// 安裝資料夾（內有 `base.scs`）。
    pub dir: PathBuf,
    pub found_by: FoundBy,
    /// 版本，取自執行檔（讀不到時為 `None`）。
    pub version: Option<Version>,
    /// DLC 封存檔的名稱（形如 `dlc_balkan_e`），按名稱排序。
    pub dlcs: Vec<String>,
}

/// 一處安裝是怎樣找到的。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FoundBy {
    /// 在 Steam 的某個遊戲庫內。
    Steam,
    /// 在 Windows 已安裝程式清單中（其他商店，或 SCS 自家安裝程式）。
    Installed,
    /// 玩家親自選定的資料夾。
    Chosen,
}

/// 遊戲版本，形如 `1.61.1.9`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Version(pub [u16; 4]);

impl Version {
    /// 一個版本樣式（`1.61.*`、`1.61.1.9`）是否涵蓋這個版本：
    /// 逐段比對，`*` 一段代表任何數字；樣式段數多於四段時，
    /// 多出的段落只有寫 `*` 才算涵蓋。
    pub fn matches(&self, pattern: &str) -> bool {
        let segments: Vec<&str> = pattern.trim().split('.').collect();
        if segments.is_empty() {
            return false;
        }
        for (index, segment) in segments.iter().enumerate() {
            if *segment == "*" {
                continue;
            }
            let segment_matches = index < 4
                && segment.parse::<u16>().is_ok_and(|number| number == self.0[index]);
            if !segment_matches {
                return false;
            }
        }
        true
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch, build] = self.0;
        write!(f, "{major}.{minor}.{patch}.{build}")
    }
}

/// 一個檔案名稱若是 DLC 封存檔（`dlc_….scs`），交回去掉 `.scs` 後的名稱。
fn dlc_archive_name(file_name: &str) -> Option<String> {
    if file_name.starts_with("dlc_") && file_name.ends_with(".scs") {
        Some(file_name.trim_end_matches(".scs").to_owned())
    } else {
        None
    }
}

impl Game {
    /// 資料夾 `dir` 內的遊戲（若該處確是一處安裝）：
    /// 封存檔與執行檔都在，而執行檔說明是哪一款。
    pub fn at(dir: &Path, found_by: FoundBy) -> Option<Self> {
        Self::listed_as(dir, found_by, None)
    }

    /// 資料夾 `dir` 內的遊戲；`listed` 是清單所載的遊戲（Steam 清單檔
    /// 或 Windows 程式清單），若有。
    ///
    /// 判斷是哪一款的次序：清單所載那款的執行檔在場便以它為準
    /// （Steam 知道自己裝了甚麼）；否則看哪一款的執行檔在場；
    /// 兩款的執行檔都在又沒有清單依據時，看封存檔內有哪一幅基礎地圖
    /// （`map/europe.mbd` 或 `map/usa.mbd`）。曾有玩家的 ATS 資料夾被
    /// 複製進 ETS2 的執行檔，只看執行檔會把該處誤認作 ETS2。
    pub fn listed_as(dir: &Path, found_by: FoundBy, listed: Option<Kind>) -> Option<Self> {
        if !dir.join("base.scs").is_file() {
            return None;
        }
        let mut executables_present: Vec<Kind> = Vec::new();
        for kind in Kind::ALL {
            if dir.join(kind.executable()).is_file() {
                executables_present.push(kind);
            }
        }
        let kind = match listed {
            Some(listed_kind) if executables_present.contains(&listed_kind) => listed_kind,
            _ => match executables_present.as_slice() {
                [] => return None,
                [only] => *only,
                _ => kind_by_base_map(dir)?,
            },
        };
        let mut dlcs: Vec<String> = Vec::new();
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            let Some(file_name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            if let Some(dlc) = dlc_archive_name(&file_name) {
                dlcs.push(dlc);
            }
        }
        dlcs.sort();
        let version = version_from_executable(&dir.join(kind.executable()));
        Some(Self { kind, dir: dir.to_path_buf(), found_by, version, dlcs })
    }

    /// 資料夾 `dir` 內的遊戲：先按 [`find`] 的方式核對是否已知的安裝
    /// （Steam 的或清單所載的），否則視為玩家選定的。
    pub fn recognise(dir: &Path) -> Option<Self> {
        let mut known_installs = Kind::ALL.into_iter().flat_map(find);
        match known_installs.find(|game| folders_match(&game.dir, dir)) {
            Some(found) => Some(found),
            None => Self::at(dir, FoundBy::Chosen),
        }
    }

    /// 這個遊戲版本是否在已驗證的範圍內（見 [`Kind::tested_versions`]）。
    pub fn tested(&self) -> bool {
        let Some(version) = self.version else { return false };
        self.kind.tested_versions().iter().any(|pattern| version.matches(pattern))
    }

    /// Steam 存放這款遊戲工作坊模組的位置，只適用於位於 Steam 遊戲庫
    /// 內的安裝（不論怎樣找到，手動選到該處也算）。
    pub fn workshop(&self) -> Option<PathBuf> {
        // `<遊戲庫>/steamapps/common/<遊戲>` 對應
        // `<遊戲庫>/steamapps/workshop/content/<應用編號>`。
        let common_folder = self.dir.parent()?;
        let steamapps_folder = common_folder.parent()?;
        let folder_named = |path: &Path, expected: &str| {
            path.file_name().is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
        };
        if !folder_named(common_folder, "common") || !folder_named(steamapps_folder, "steamapps") {
            return None;
        }
        let workshop_folder =
            steamapps_folder.join("workshop").join("content").join(self.kind.steam_app());
        if workshop_folder.is_dir() { Some(workshop_folder) } else { None }
    }

    /// 插件應放進的資料夾。
    pub fn plugins_dir(&self) -> PathBuf {
        self.dir.join("bin").join("win_x64").join("plugins")
    }
}

/// 這部電腦上遊戲 `kind` 的每一處安裝：先是 Steam 的（逐個遊戲庫），
/// 然後是 Windows 清單所載的其他來源；同一資料夾只列一次，
/// 以先找到的為準。
pub fn find(kind: Kind) -> Vec<Game> {
    let mut installs: Vec<Game> = Vec::new();
    let mut record = |candidate: Option<Game>| {
        if let Some(game) = candidate
            && !installs.iter().any(|known| folders_match(&known.dir, &game.dir))
        {
            installs.push(game);
        }
    };
    if let Some(steam_folder) = places::steam() {
        for library in places::steam_libraries(&steam_folder) {
            record(steam_library_install(kind, &library));
        }
    }
    for (program_name, location) in places::installed_programs() {
        if kind.is_program(&program_name) {
            // Steam 的遊戲也會出現在清單中，那些在上面已找到。
            record(Game::listed_as(&location, FoundBy::Installed, Some(kind)));
        }
    }
    // 名稱對得上、實際卻是另一款遊戲的資料夾，不算這款遊戲的安裝。
    installs.retain(|game| game.kind == kind);
    installs
}

/// 一個 Steam 遊戲庫內遊戲 `kind` 的安裝（若該庫有裝）：
/// 從其 `appmanifest_<編號>.acf` 讀出資料夾名稱再核實。
fn steam_library_install(kind: Kind, library: &Path) -> Option<Game> {
    let steamapps = library.join("steamapps");
    let manifest_name = format!("appmanifest_{}.acf", kind.steam_app());
    let manifest_text = std::fs::read_to_string(steamapps.join(manifest_name)).ok()?;
    let folder_name = steam_install_dir(&manifest_text, kind)?;
    Game::listed_as(&steamapps.join("common").join(folder_name), FoundBy::Steam, Some(kind))
}

/// 是否有支援的遊戲正在運行（兩款之中任何一處安裝）。
pub fn running() -> bool {
    any_process_running(&Kind::ALL.map(Kind::process_file_name))
}

/// 從程序清單項目取出其執行檔名稱。
fn process_entry_name(entry: &PROCESSENTRY32W) -> String {
    let name_length = entry.szExeFile.iter().position(|&unit| unit == 0).unwrap_or(entry.szExeFile.len());
    String::from_utf16_lossy(&entry.szExeFile[..name_length])
}

/// 名稱為 `names` 之一的程序（Windows 所見的寫法）是否正在運行。
fn any_process_running(names: &[&str]) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    // SAFETY: 取得程序清單的快照，於函數末尾關閉。
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else { return false };
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut found = false;
    // SAFETY: 快照已開啟；`entry` 是局部變數且已按呼叫要求填好大小。
    let mut has_entry = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
    while has_entry {
        let running_name = process_entry_name(&entry);
        if names.iter().any(|wanted| running_name.eq_ignore_ascii_case(wanted)) {
            found = true;
            break;
        }
        // SAFETY: 同上，開啟中的快照與已填好大小的 `entry`。
        has_entry = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
    }
    // SAFETY: 快照最後一次使用後，在此關閉一次。
    unsafe {
        let _ = CloseHandle(snapshot);
    }
    found
}

/// 安裝資料夾 `dir` 的封存檔內放的是哪一款遊戲的基礎地圖
/// （兩幅都有或都沒有、或讀不到時為 `None`）。
fn kind_by_base_map(dir: &Path) -> Option<Kind> {
    let files = yestplay_mapdata::files::GameFiles::open(dir).ok()?;
    let carries_map = |kind: Kind| {
        files.read(&format!("map/{}.mbd", kind.base_map())).ok().flatten().is_some()
    };
    let mut matching = Kind::ALL.into_iter().filter(|kind| carries_map(*kind));
    match (matching.next(), matching.next()) {
        (Some(kind), None) => Some(kind),
        _ => None,
    }
}

/// 從遊戲 `kind` 的 `appmanifest_<編號>.acf` 原文，讀出它在 Steam
/// 遊戲庫內的資料夾名稱。
pub fn steam_install_dir(manifest: &str, kind: Kind) -> Option<String> {
    let parsed = vdf::parse(manifest)?;
    let state = parsed.get("AppState")?;
    let app_id_matches = state.get("appid")?.text()? == kind.steam_app();
    if !app_id_matches {
        return None;
    }
    state.get("installdir")?.text().map(str::to_owned)
}

/// 兩個路徑是否指向同一資料夾：先盡量解析成真實路徑，
/// 再不分大小寫比較，並忽略尾隨的斜線。
fn folders_match(a: &Path, b: &Path) -> bool {
    fn comparison_key(path: &Path) -> String {
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        resolved.to_string_lossy().to_lowercase().trim_end_matches(['\\', '/']).to_owned()
    }
    comparison_key(a) == comparison_key(b)
}

/// 把版本資源的兩個 32 位元值拆成四段版本號。
fn unpack_version(high_dword: u32, low_dword: u32) -> Version {
    Version([(high_dword >> 16) as u16, high_dword as u16, (low_dword >> 16) as u16, low_dword as u16])
}

/// 一個執行檔的檔案版本（取自其版本資源），沒有則為 `None`。
fn version_from_executable(path: &Path) -> Option<Version> {
    let file = HSTRING::from(path.as_os_str());
    // SAFETY: 緩衝區大小按 Windows 所要求配置，只經該緩衝區讀取；
    // 固定資訊確認存在且長度足夠後才讀。
    unsafe {
        let size = GetFileVersionInfoSizeW(&file, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&file, None, size, data.as_mut_ptr().cast()).ok()?;
        let mut info: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut length = 0u32;
        if !VerQueryValueW(data.as_ptr().cast(), w!("\\"), &mut info, &mut length).as_bool()
            || info.is_null()
            || (length as usize) < size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        // 資訊位於 `data` 位元組緩衝區之內，對齊方式不定，故以未對齊方式讀取。
        let fixed = std::ptr::read_unaligned(info as *const VS_FIXEDFILEINFO);
        Some(unpack_version(fixed.dwFileVersionMS, fixed.dwFileVersionLS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_workshop_of_the_steam_library_the_game_is_in() {
        let root = std::env::temp_dir().join(format!("yestplay-workshop-{}", std::process::id()));
        let library = root.join("SteamLibrary").join("steamapps");
        let workshop = library.join("workshop").join("content").join("227300");
        std::fs::create_dir_all(&workshop).unwrap();
        let game =
            |dir: PathBuf| Game { kind: Kind::Ets2, dir, found_by: FoundBy::Chosen, version: None, dlcs: vec![] };
        // 手動選到該處，仍是該遊戲庫的遊戲。
        assert_eq!(game(library.join("common").join("Euro Truck Simulator 2")).workshop(), Some(workshop));
        // 其他位置則沒有工作坊。
        assert_eq!(game(root.join("Games").join("Euro Truck Simulator 2")).workshop(), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 資料夾內是哪一款遊戲：清單所載那款的執行檔在場便以它為準，
    /// 否則看在場的執行檔；兩款都在又無清單依據時，看封存檔內的基礎地圖。
    #[test]
    fn tells_which_game_a_folder_is_with_both_executables() {
        let root = std::env::temp_dir().join(format!("yestplay-game-kind-{}", std::process::id()));
        let install = |name: &str, executables: &[Kind], map: Option<&str>| {
            let dir = root.join(name);
            std::fs::create_dir_all(dir.join("bin").join("win_x64")).unwrap();
            for kind in executables {
                std::fs::write(dir.join(kind.executable()), b"").unwrap();
            }
            let files: Vec<(String, Vec<u8>)> =
                map.map(|map| vec![(format!("map/{map}.mbd"), b"mbd".to_vec())]).unwrap_or_default();
            std::fs::write(dir.join("base.scs"), crate::game_mod::zip(&files)).unwrap();
            dir
        };
        let kind = |dir: &Path, listed| Game::listed_as(dir, FoundBy::Chosen, listed).map(|game| game.kind);
        // ATS，另被複製進 ETS2 的執行檔。
        let ats = install("ats", &[Kind::Ets2, Kind::Ats], Some("usa"));
        assert_eq!(kind(&ats, Some(Kind::Ats)), Some(Kind::Ats), "Steam's ATS install");
        assert_eq!(kind(&ats, None), Some(Kind::Ats), "chosen by hand: its map says");
        assert_eq!(Game::at(&ats, FoundBy::Chosen).map(|game| game.kind), Some(Kind::Ats));
        // 只有一款的執行檔：便是那款，不論清單怎樣寫
        // （其後 `find` 會因種類不符而不列入）。
        let ets2 = install("ets2", &[Kind::Ets2], Some("europe"));
        assert_eq!(kind(&ets2, None), Some(Kind::Ets2));
        assert_eq!(kind(&ets2, Some(Kind::Ats)), Some(Kind::Ets2));
        // 兩款的執行檔都在、無清單依據、又無基礎地圖可辨：兩款都不算。
        let unknown = install("unknown", &[Kind::Ets2, Kind::Ats], None);
        assert_eq!(kind(&unknown, None), None);
        // 沒有執行檔：不是遊戲安裝。
        assert_eq!(kind(&install("none", &[], Some("europe")), None), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tells_a_tested_version() {
        let game = |kind, version| Game { kind, dir: PathBuf::new(), found_by: FoundBy::Steam, version, dlcs: vec![] };
        assert!(game(Kind::Ets2, Some(Version([1, 61, 1, 9]))).tested());
        assert!(game(Kind::Ets2, Some(Version([1, 62, 0, 1]))).tested());
        assert!(!game(Kind::Ets2, Some(Version([1, 59, 1, 3]))).tested());
        assert!(!game(Kind::Ets2, None).tested());
        assert!(game(Kind::Ats, Some(Version([1, 62, 0, 4]))).tested());
        assert!(!game(Kind::Ats, Some(Version([1, 61, 3, 18]))).tested());
    }

    #[test]
    fn reads_the_folder_steam_installed_the_game_in() {
        let manifest = "\"AppState\"\n{\n\t\"appid\"\t\t\"227300\"\n\t\"installdir\"\t\t\"Euro Truck Simulator 2\"\n}";
        assert_eq!(steam_install_dir(manifest, Kind::Ets2).as_deref(), Some("Euro Truck Simulator 2"));
        // 另一款遊戲的清單檔，屬於那一款。
        let ats = "\"AppState\" { \"appid\" \"270880\" \"installdir\" \"American\" }";
        assert_eq!(steam_install_dir(ats, Kind::Ets2), None);
        assert_eq!(steam_install_dir(ats, Kind::Ats).as_deref(), Some("American"));
        // 缺少欄位或原文無法解析時沒有結果。
        assert_eq!(steam_install_dir("\"AppState\" { \"appid\" \"227300\" }", Kind::Ets2), None);
        assert_eq!(steam_install_dir("not a manifest {", Kind::Ets2), None);
    }

    #[test]
    fn knows_the_game_the_plugin_says() {
        for kind in Kind::ALL {
            assert_eq!(Kind::of_bridge(yestplay_shared::game_number(kind.sdk_id())), Some(kind));
        }
        assert_eq!(Kind::of_bridge(0), None);
    }

    #[test]
    fn knows_each_game_in_windows_list_of_programs() {
        assert!(Kind::Ets2.is_program("Euro Truck Simulator 2"));
        assert!(!Kind::Ets2.is_program("Euro Truck Simulator 2 Demo"));
        assert!(!Kind::Ets2.is_program("American Truck Simulator"));
        assert!(Kind::Ats.is_program("American Truck Simulator"));
        assert!(!Kind::Ats.is_program("Euro Truck Simulator 2"));
        // 大小寫不拘，試玩版字樣同樣不拘。
        assert!(Kind::Ets2.is_program("EURO TRUCK SIMULATOR 2"));
        assert!(!Kind::Ets2.is_program("Euro Truck Simulator 2 DEMO"));
    }

    #[test]
    fn matches_the_games_version_patterns() {
        let version = Version([1, 61, 1, 9]);
        assert_eq!(version.to_string(), "1.61.1.9");
        assert!(version.matches("1.61.*") && version.matches("1.61.1.9") && version.matches("1.*"));
        assert!(!version.matches("1.60.*") && !version.matches("1.6.*") && !version.matches(""));
        // 樣式前後空白忽略；多出的段落只有 `*` 才涵蓋。
        assert!(version.matches(" 1.61.* "));
        assert!(version.matches("1.61.1.9.*"));
        assert!(!version.matches("1.61.1.9.5"));
        assert!(!version.matches("1..*"));
        assert!(version.matches("*"));
    }

    #[test]
    fn dlc_archive_names_are_taken_whole() {
        assert_eq!(dlc_archive_name("dlc_balkan_e.scs").as_deref(), Some("dlc_balkan_e"));
        // 重複的 `.scs` 尾綴一併去掉，與原本的去尾綴行為一致。
        assert_eq!(dlc_archive_name("dlc_x.scs.scs").as_deref(), Some("dlc_x"));
        assert_eq!(dlc_archive_name("base.scs"), None);
        assert_eq!(dlc_archive_name("dlc_x.zip"), None);
        assert_eq!(dlc_archive_name("DLC_x.scs"), None);
    }

    /// 真實環境：印出這部電腦上找到的安裝。
    /// `cargo test -p yestplay-setup -- --ignored --nocapture`
    #[test]
    #[ignore = "looks at the PC's installs"]
    fn finds_the_game_on_this_pc() {
        for game in Kind::ALL.into_iter().flat_map(find) {
            println!(
                "{:?} {} ({:?}): version {:?}, {} DLCs, workshop {:?}, its base map {:?}",
                game.kind,
                game.dir.display(),
                game.found_by,
                game.version.map(|v| v.to_string()),
                game.dlcs.len(),
                game.workshop(),
                kind_by_base_map(&game.dir)
            );
            assert_eq!(kind_by_base_map(&game.dir), Some(game.kind), "its archives' map is its own");
        }
    }
}
