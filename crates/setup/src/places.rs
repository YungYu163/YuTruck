//! 玩家電腦上各個位置的查找：文件資料夾、Steam 資料夾與其遊戲庫，
//! 以及 Windows 已安裝程式清單所載的位置。
//!
//! 這裡只負責「在哪裡」，不判斷該處的內容是否屬於哪一款遊戲；
//! 路徑的先後次序與去重方式屬於行為的一部分，改動時須一併核對呼叫端。

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
    RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::UI::Shell::{FOLDERID_Documents, FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::game::Kind;
use crate::vdf;

/// 把 shell 交回的已知資料夾路徑轉成自有路徑，並釋放其記憶體。
fn take_shell_folder_path(received: windows::core::Result<PWSTR>) -> Option<PathBuf> {
    // SAFETY: 成功時指標指向 CoTaskMem 配置的字串；先複製內容，再釋放該配置。
    unsafe {
        let raw = received.ok()?;
        let copied = raw.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw.0 as *const _));
        copied
    }
}

/// 列出一個資料夾的項目；資料夾不存在或個別項目讀不到時略過該項。
fn directory_entries(folder: &Path) -> impl Iterator<Item = std::fs::DirEntry> {
    std::fs::read_dir(folder).into_iter().flatten().flatten()
}

/// 保留每個鍵第一次出現的路徑，次序不變。
fn keep_first_by_key(paths: Vec<PathBuf>, key_of: impl Fn(&Path) -> String) -> Vec<PathBuf> {
    let mut seen_keys: Vec<String> = Vec::new();
    let mut kept: Vec<PathBuf> = Vec::new();
    for path in paths {
        let key = key_of(&path);
        if !seen_keys.contains(&key) {
            seen_keys.push(key);
            kept.push(path);
        }
    }
    kept
}

/// 玩家的「文件」資料夾實際所在位置（可能已搬到 OneDrive 等處）。
pub fn documents() -> Option<PathBuf> {
    // SAFETY: 呼叫本身不保留指標；回傳值交由上面的輔助函數複製及釋放。
    take_shell_folder_path(unsafe { SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None) })
}

/// 玩家的漫遊應用程式資料夾（`%APPDATA%`），TruckersMP 安裝於此。
pub fn roaming() -> Option<PathBuf> {
    // SAFETY: 與 `documents` 相同，回傳字串由輔助函數處理。
    take_shell_folder_path(unsafe { SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None) })
}

/// 可能放有遊戲 `kind` 文件資料夾的每一處，Windows 所報的位置排在最前：
/// 其次是使用者主目錄下的 `Documents`、各個 OneDrive 根目錄下的子資料夾
/// （OneDrive 會以玩家語言命名「文件」，例如 Belgeler、Dokumente），
/// 最後是 Steam 啟動選項以 `-homedir` 指定的位置及其上一層。
/// Windows 與遊戲對「文件」在哪裡的看法可以不一致，例如備份到 OneDrive
/// 後又取消，或遊戲資料夾是 OneDrive 從另一部電腦帶過來的。
pub fn documents_folders(kind: Kind) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(folder) = documents() {
        candidates.push(folder);
    }
    if let Some(profile_root) = std::env::var_os("USERPROFILE") {
        candidates.push(PathBuf::from(profile_root).join("Documents"));
    }
    for variable in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        let Some(root) = std::env::var_os(variable) else { continue };
        for entry in directory_entries(Path::new(&root)) {
            let path = entry.path();
            if path.is_dir() {
                candidates.push(path);
            }
        }
    }
    // `-homedir` 給出的資料夾可能是遊戲資料夾本身，也可能只是它的上一層，
    // 因此兩者都列為候選，上一層在前。
    for home in homes_from_launch_options(kind) {
        if let Some(parent) = home.parent() {
            candidates.push(parent.to_path_buf());
        }
        candidates.push(home);
    }
    keep_first_by_key(candidates, |path| path.to_string_lossy().to_lowercase())
}

/// Steam 各帳戶的啟動選項中，遊戲 `kind` 以 `-homedir` 指定的資料夾。
/// 曾有玩家的遊戲放在 `D:\ETS2`，只看「文件」會讀到沒有模組的舊存檔。
fn homes_from_launch_options(kind: Kind) -> Vec<PathBuf> {
    let Some(steam_folder) = steam() else { return Vec::new() };
    let mut homes = Vec::new();
    for user in directory_entries(&steam_folder.join("userdata")) {
        let config_path = user.path().join("config").join("localconfig.vdf");
        let Ok(text) = std::fs::read_to_string(config_path) else { continue };
        let Some(parsed) = vdf::parse(&text) else { continue };
        if let Some(home) = steam_launch_options_for(&parsed, kind).and_then(homedir_argument) {
            homes.push(home);
        }
    }
    homes
}

/// 在一位 Steam 使用者的 `localconfig.vdf` 中，取出遊戲 `kind` 的啟動選項原文
/// （鍵名大小寫由 VDF 讀取層處理）。
fn steam_launch_options_for(config: &vdf::Value, kind: Kind) -> Option<&str> {
    let steam_node = config.get("UserLocalConfigStore")?.get("Software")?.get("Valve")?.get("Steam")?;
    steam_node.get("apps")?.get(kind.steam_app())?.get("LaunchOptions")?.text()
}

/// 把啟動選項拆成詞彙：引號包住的部分視為一詞，引號本身不保留。
fn split_option_words(options: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut inside_quotes = false;
    for character in options.chars() {
        match character {
            '"' => inside_quotes = !inside_quotes,
            blank if blank.is_whitespace() && !inside_quotes => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            }
            other => current.push(other),
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// 啟動選項中 `-homedir` 後面所指的資料夾（路徑含空格時會被引號包住）。
/// 後面若緊接另一個選項旗標，視為沒有給出資料夾。
fn homedir_argument(options: &str) -> Option<PathBuf> {
    let words = split_option_words(options);
    let flag_at = words.iter().position(|word| word.eq_ignore_ascii_case("-homedir"))?;
    let value = words.get(flag_at + 1)?;
    if value.starts_with('-') {
        return None;
    }
    Some(PathBuf::from(value))
}

/// YestPlay 在「文件」內的自家資料夾（以 Windows 所報的「文件」為準，
/// 與插件尋找的位置一致）：放日誌與畫面模組，後者由插件掛入遊戲。
pub fn yestplay_documents() -> Option<PathBuf> {
    documents().map(|folder| folder.join("YestPlay"))
}

/// 遊戲 `kind` 在「文件」內的自家資料夾：存檔、模組與設定都在裡面。
/// 在 [`documents_folders`] 的候選中，取遊戲最後寫入設定的那一個；
/// 若一處都沒有（遊戲從未啟動），用 Windows「文件」之下的預設位置。
pub fn game_documents(kind: Kind) -> Option<PathBuf> {
    match newest_game_folder(&documents_folders(kind), kind) {
        Some(found) => Some(found),
        None => documents().map(|folder| folder.join(kind.name())),
    }
}

/// 在候選的「文件」資料夾中，找出遊戲資料夾的 `config.cfg` 最遲寫入者；
/// 寫入時間相同時，較早出現的候選勝出。
fn newest_game_folder(folders: &[PathBuf], kind: Kind) -> Option<PathBuf> {
    let mut champion: Option<(std::time::SystemTime, PathBuf)> = None;
    for candidate in folders.iter().map(|folder| folder.join(kind.name())) {
        let Ok(written_at) = std::fs::metadata(candidate.join("config.cfg")).and_then(|info| info.modified())
        else {
            continue;
        };
        let beats_champion = match &champion {
            None => true,
            Some((best_at, _)) => written_at > *best_at,
        };
        if beats_champion {
            champion = Some((written_at, candidate));
        }
    }
    champion.map(|(_, folder)| folder)
}

/// 目前登入的 Steam 帳戶在 `userdata` 內的資料夾（以帳戶編號命名），
/// Steam Cloud 把遊戲存檔放在那裡。Steam 運行中以它所報的帳戶為準，
/// 否則看 `config/loginusers.vdf` 中最後登入者。只有該帳戶的存檔
/// 屬於遊戲本身；其他帳戶的存檔遊戲不會顯示。
pub fn steam_user() -> Option<PathBuf> {
    let steam_folder = steam()?;
    let account = registry_dword(HKEY_CURRENT_USER, w!("Software\\Valve\\Steam\\ActiveProcess"), w!("ActiveUser"))
        .filter(|&number| number != 0)
        .or_else(|| {
            let text = std::fs::read_to_string(steam_folder.join("config").join("loginusers.vdf")).ok()?;
            most_recent_account(&text)
        })?;
    let folder = steam_folder.join("userdata").join(account.to_string());
    if folder.is_dir() { Some(folder) } else { None }
}

/// 這部電腦上每個 Steam 帳戶在 `userdata` 內的資料夾，按路徑排序
/// （移除程式時要逐一處理所有帳戶的存檔）。
pub fn steam_users() -> Vec<PathBuf> {
    let Some(steam_folder) = steam() else { return Vec::new() };
    let mut folders: Vec<PathBuf> = directory_entries(&steam_folder.join("userdata"))
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    folders
}

/// 從 `loginusers.vdf` 原文讀出最後登入帳戶的編號：取 `timestamp`
/// 最大者（相同時取較後出現的一個），其 64 位元 Steam 編號減去
/// 個人帳戶的基數即是帳戶編號。
fn most_recent_account(text: &str) -> Option<u32> {
    const INDIVIDUAL_ACCOUNT_BASE: u64 = 76_561_197_960_265_728;
    let parsed = vdf::parse(text)?;
    let users = parsed.get("users")?;
    let mut latest: Option<(&str, u64)> = None;
    for (id, user) in users.entries() {
        let Some(stamp) = user.get("timestamp").and_then(|value| value.text()).and_then(|raw| raw.parse::<u64>().ok())
        else {
            continue;
        };
        // 用 >= 取代，令時間相同時較後出現的帳戶勝出，與原本的取最大行為一致。
        if latest.is_none_or(|(_, best)| stamp >= best) {
            latest = Some((id.as_str(), stamp));
        }
    }
    let (id, _) = latest?;
    let full_id: u64 = id.parse().ok()?;
    u32::try_from(full_id.checked_sub(INDIVIDUAL_ACCOUNT_BASE)?).ok()
}

/// Steam 的資料夾，以登錄檔所載為準（先看目前使用者，再看整部機器），
/// 並換成 Windows 的命名寫法：Steam 自己記的是全小寫加斜線，
/// 例如 `c:/program files (x86)/steam`。
pub fn steam() -> Option<PathBuf> {
    let recorded = registry_text(HKEY_CURRENT_USER, w!("Software\\Valve\\Steam"), w!("SteamPath"))
        .or_else(|| registry_text(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\WOW6432Node\\Valve\\Steam"), w!("InstallPath")))?;
    let folder = PathBuf::from(recorded);
    if folder.is_dir() { Some(windows_name(&folder)) } else { None }
}

/// 把路徑換成 Windows 的命名寫法：每一層用回其原有大小寫、以反斜線
/// 連接，並用 [`plain`] 的平實形式；查不到時（路徑不存在）原樣交回。
pub fn windows_name(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(real) => plain(&real),
        Err(_) => path.to_path_buf(),
    }
}

/// 路徑的平實形式：`\\?\C:\x` 寫成 `C:\x`，`\\?\UNC\server\share\x`
/// 寫成 `\\server\share\x`，其餘原樣。長形式是 `canonicalize` 的產物，
/// 而 WebView2 不會從那樣命名的資料夾提供檔案。
pub fn plain(path: &Path) -> PathBuf {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    let head = match parts.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::VerbatimDisk(letter) => format!("{}:\\", char::from(letter)),
            Prefix::VerbatimUNC(server, share) => {
                format!(r"\\{}\{}\", server.to_string_lossy(), share.to_string_lossy())
            }
            _ => return path.to_path_buf(),
        },
        _ => return path.to_path_buf(),
    };
    let mut rebuilt = PathBuf::from(head);
    for part in parts {
        if !matches!(part, Component::RootDir) {
            rebuilt.push(part.as_os_str());
        }
    }
    rebuilt
}

/// Steam 的各個遊戲庫資料夾（每個都含 `steamapps`），資料來自
/// `libraryfolders.vdf`；Steam 自己的資料夾排在最前，重複者只留首次。
pub fn steam_libraries(steam: &Path) -> Vec<PathBuf> {
    let listing = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")).ok();
    let mut libraries: Vec<PathBuf> = vec![steam.to_path_buf()];
    if let Some(text) = listing.as_deref() {
        for path in library_paths(text) {
            libraries.push(windows_name(&path));
        }
    }
    keep_first_by_key(libraries, |path| {
        path.to_string_lossy().to_lowercase().replace('/', "\\").trim_end_matches('\\').to_owned()
    })
}

/// 從 `libraryfolders.vdf` 原文讀出各遊戲庫的路徑，次序照檔案所列。
pub fn library_paths(text: &str) -> Vec<PathBuf> {
    let Some(parsed) = vdf::parse(text) else { return Vec::new() };
    let Some(folders) = parsed.get("libraryfolders") else { return Vec::new() };
    let mut paths = Vec::new();
    for (_, folder) in folders.entries() {
        if let Some(raw) = folder.get("path").and_then(|value| value.text()) {
            paths.push(PathBuf::from(raw));
        }
    }
    paths
}

/// Windows 已安裝程式清單中的每個程式（目前使用者與整部機器、
/// 64 位元與 32 位元三處）：名稱及其安裝位置，兩者都有記載才列入。
pub fn installed_programs() -> Vec<(String, PathBuf)> {
    let uninstall_roots = [
        (HKEY_LOCAL_MACHINE, w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall")),
        (HKEY_LOCAL_MACHINE, w!("SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall")),
        (HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall")),
    ];
    let mut programs: Vec<(String, PathBuf)> = Vec::new();
    for (hive, root) in uninstall_roots {
        for subkey in registry_subkey_names(hive, root) {
            // SAFETY: `root` 是上面寫死的登錄路徑之一，轉成字串不會越界。
            let root_text = unsafe { root.to_string() }.unwrap_or_default();
            let key_text = HSTRING::from(format!("{root_text}\\{subkey}"));
            let key = PCWSTR(key_text.as_ptr());
            let display = registry_text(hive, key, w!("DisplayName"));
            let location = registry_text(hive, key, w!("InstallLocation"));
            let (Some(display), Some(location)) = (display, location) else { continue };
            if location.trim().is_empty() {
                continue;
            }
            programs.push((display, PathBuf::from(location.trim().trim_matches('"'))));
        }
    }
    programs
}

/// 一個登錄機碼之下的子機碼名稱，按登錄檔列舉的次序。
fn registry_subkey_names(hive: HKEY, path: PCWSTR) -> Vec<String> {
    let mut key = HKEY::default();
    // SAFETY: `hive` 是預定義機碼、`path` 是靜態字串；`key` 是本函數的局部變數。
    if unsafe { RegOpenKeyExW(hive, path, None, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut names: Vec<String> = Vec::new();
    let mut index = 0u32;
    loop {
        let mut buffer = [0u16; 256];
        let mut length = buffer.len() as u32;
        // SAFETY: 機碼已開啟；緩衝區屬本函數，`length` 說明可寫入的長度。
        let status =
            unsafe { RegEnumKeyExW(key, index, Some(PWSTR(buffer.as_mut_ptr())), &mut length, None, None, None, None) };
        if status != ERROR_SUCCESS {
            break;
        }
        names.push(String::from_utf16_lossy(&buffer[..length as usize]));
        index += 1;
    }
    // SAFETY: 機碼在上面開啟，用完後在此關閉一次。
    unsafe {
        let _ = RegCloseKey(key);
    }
    names
}

/// 登錄檔中的一個文字值，沒有則為 `None`。
pub fn registry_text(hive: HKEY, path: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: 緩衝區屬本函數，`size` 以位元組說明可寫入的長度。
    let status = unsafe {
        RegGetValueW(hive, path, name, RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&mut size))
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

/// 登錄檔中的一個數字值（`REG_DWORD`），沒有則為 `None`。
fn registry_dword(hive: HKEY, path: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: `value` 屬本函數，`size` 以位元組說明可寫入的長度。
    let status = unsafe {
        RegGetValueW(hive, path, name, RRF_RT_REG_DWORD, None, Some((&raw mut value).cast()), Some(&mut size))
    };
    if status == ERROR_SUCCESS { Some(value) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_steam_account_signed_in_last_is_the_one_with_the_latest_sign_in() {
        // Steam 現時的寫法：不再有「MostRecent」，每個帳戶記其最後登入時間。
        let text = r#""users"
{
	"76561198242544978"
	{
		"AccountName"		"a"
		"timestamp"		"1794742335"
	}
	"76561198946110255"
	{
		"timestamp"		"1783713958"
	}
}
"#;
        assert_eq!(most_recent_account(text), Some(282_279_250));
        // 另一個帳戶其後登入過。
        assert_eq!(most_recent_account(&text.replace("1783713958", "1799999999")), Some(985_844_527));
        assert_eq!(most_recent_account("\"users\" { }"), None);
        assert_eq!(most_recent_account("not vdf {"), None);
    }

    #[test]
    fn most_recent_account_tie_goes_to_the_later_entry() {
        // 兩個帳戶登入時間相同時，較後出現的一個勝出。
        let text = r#""users" { "76561198000000001" { "timestamp" "100" } "76561198000000002" { "timestamp" "100" } }"#;
        assert_eq!(most_recent_account(text), Some(397_342_74));
        // 沒有 timestamp 的帳戶不參與比較；編號小於基數者不成立。
        let text = r#""users" { "76561198000000001" { "AccountName" "a" } }"#;
        assert_eq!(most_recent_account(text), None);
        let text = r#""users" { "123" { "timestamp" "100" } }"#;
        assert_eq!(most_recent_account(text), None);
    }

    const GAME_FOLDER: &str = "Euro Truck Simulator 2";

    #[test]
    fn finds_the_game_folder_the_game_uses_wherever_documents_is() {
        let root = std::env::temp_dir().join(format!("yestplay-places-{}", std::process::id()));
        let (windows, onedrive, empty) =
            (root.join("Documents"), root.join("OneDrive").join("Belgeler"), root.join("x"));
        for folder in [&windows, &onedrive] {
            std::fs::create_dir_all(folder.join(GAME_FOLDER)).unwrap();
        }
        std::fs::create_dir_all(&empty).unwrap();
        // 只有 OneDrive 那處有遊戲設定，便是它。
        std::fs::write(onedrive.join(GAME_FOLDER).join("config.cfg"), "uset g_lang \"tr_tr\"").unwrap();
        let folders = [windows.clone(), onedrive.clone(), empty.clone()];
        assert_eq!(newest_game_folder(&folders, Kind::Ets2), Some(onedrive.join(GAME_FOLDER)));
        // 兩處都有：取最後寫入的一處。
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(windows.join(GAME_FOLDER).join("config.cfg"), "uset g_lang \"en_us\"").unwrap();
        assert_eq!(newest_game_folder(&folders, Kind::Ets2), Some(windows.join(GAME_FOLDER)));
        // 一處都未玩過。
        assert_eq!(newest_game_folder(&[empty], Kind::Ets2), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn names_folders_plainly() {
        assert_eq!(plain(Path::new(r"\\?\C:\Users\a\WestPlay\ui")), Path::new(r"C:\Users\a\WestPlay\ui"));
        assert_eq!(plain(Path::new(r"\\?\UNC\server\share\ui")), Path::new(r"\\server\share\ui"));
        assert_eq!(plain(Path::new(r"C:\Users\a\ui")), Path::new(r"C:\Users\a\ui"));
        assert_eq!(plain(Path::new(r"\\server\share\ui")), Path::new(r"\\server\share\ui"));
        // 相對路徑與只有磁碟機的長形式。
        assert_eq!(plain(Path::new(r"relative\ui")), Path::new(r"relative\ui"));
        assert_eq!(plain(Path::new(r"\\?\D:\")), Path::new(r"D:\"));
    }

    #[test]
    fn names_a_folder_as_windows_does() {
        // 以 Steam 記錄自身資料夾的寫法給出：全小寫、斜線。
        let windows = std::env::var("SystemRoot").unwrap();
        let as_steam_writes = windows.to_lowercase().replace('\\', "/");
        assert_eq!(windows_name(Path::new(&as_steam_writes)), Path::new(&windows));
        // 不存在的資料夾原樣交回。
        assert_eq!(windows_name(Path::new("q:/not/there")), Path::new("q:/not/there"));
    }

    #[test]
    fn reads_the_libraries_steam_lists() {
        let text = "\"libraryfolders\" { \"0\" { \"path\" \"C:\\\\Program Files (x86)\\\\Steam\" } \"1\" { \"path\" \"D:\\\\SteamLibrary\" } }";
        assert_eq!(
            library_paths(text),
            vec![PathBuf::from(r"C:\Program Files (x86)\Steam"), PathBuf::from(r"D:\SteamLibrary")]
        );
        assert!(library_paths("not a vdf {").is_empty());
        // 沒有 path 的一項略過，其餘照列。
        let text = "\"libraryfolders\" { \"0\" { \"label\" \"x\" } \"1\" { \"path\" \"E:\\\\Lib\" } }";
        assert_eq!(library_paths(text), vec![PathBuf::from(r"E:\Lib")]);
        assert!(library_paths("\"other\" { }").is_empty());
    }

    #[test]
    fn reads_the_home_the_game_is_told_to_keep() {
        assert_eq!(homedir_argument(r"-homedir D:\ETS2"), Some(PathBuf::from(r"D:\ETS2")));
        assert_eq!(
            homedir_argument(r#"-nointro -HOMEDIR "D:\My Games\ETS2" -64bit"#),
            Some(PathBuf::from(r"D:\My Games\ETS2"))
        );
        assert_eq!(homedir_argument("-nointro -64bit"), None);
        assert_eq!(homedir_argument("-homedir -nointro"), None);
        assert_eq!(homedir_argument(""), None);
        // 旗標後沒有值、或值是空引號，都不算給出資料夾；第一個旗標為準。
        assert_eq!(homedir_argument("-homedir"), None);
        assert_eq!(homedir_argument("-homedir \"\" -nointro"), None);
        assert_eq!(homedir_argument(r"-homedir D:\A -homedir D:\B"), Some(PathBuf::from(r"D:\A")));
        // Steam 保存的寫法：引號與反斜線已轉義，鍵名用其自家大小寫。
        let config = vdf::parse(
            r#""UserLocalConfigStore" { "Software" { "Valve" { "Steam" { "apps" {
                "270880" { "LaunchOptions" "-homedir E:\\ATS" }
                "227300" { "LastPlayed" "1792500000" "LaunchOptions" "-homedir \"D:\\My Games\\ETS2\"" }
            } } } } }"#,
        )
        .unwrap();
        assert_eq!(
            steam_launch_options_for(&config, Kind::Ets2).and_then(homedir_argument),
            Some(PathBuf::from(r"D:\My Games\ETS2"))
        );
        // 每款遊戲各看自己的。
        assert_eq!(
            steam_launch_options_for(&config, Kind::Ats).and_then(homedir_argument),
            Some(PathBuf::from(r"E:\ATS"))
        );
    }

    #[test]
    fn a_home_given_as_the_game_folder_or_the_one_holding_it_is_found() {
        let root = std::env::temp_dir().join(format!("yestplay-homedir-{}", std::process::id()));
        let (documents, home) = (root.join("Documents"), root.join("ETS2"));
        std::fs::create_dir_all(documents.join(GAME_FOLDER)).unwrap();
        std::fs::create_dir_all(home.join(GAME_FOLDER)).unwrap();
        // 「文件」內有舊的遊戲資料夾，現時用的在指定的 home 內。
        std::fs::write(documents.join(GAME_FOLDER).join("config.cfg"), "old").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(home.join(GAME_FOLDER).join("config.cfg"), "now").unwrap();
        // `-homedir <root>\ETS2`：給出的資料夾與其上一層都是候選。
        let given = |folder: PathBuf| vec![documents.clone(), folder.parent().unwrap().to_path_buf(), folder];
        assert_eq!(newest_game_folder(&given(home.clone()), Kind::Ets2), Some(home.join(GAME_FOLDER)));
        // `-homedir "<root>\ETS2\Euro Truck Simulator 2"`：同一個資料夾。
        assert_eq!(newest_game_folder(&given(home.join(GAME_FOLDER)), Kind::Ets2), Some(home.join(GAME_FOLDER)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
