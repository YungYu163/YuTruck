//! TruckersMP 的地圖，給車機一張專屬地圖用。
//!
//! TruckersMP 把自家封包掛進遊戲的 mod pool（game.log 記作
//! `[fs] device <TruckersMP>\installation/data/ets2/mods/<pack>.mp mounted to mod pool.`，
//! 按其掛載次序），玩家檔案的 mod 一律不掛。少數封包帶地圖 sector，
//! 以同名取代原版地圖的 sector（其總部、活動場地一類），掛哪幾個隨
//! 活動而定。所以在 TruckersMP 上所有玩家檔案玩的是同一張地圖：遊戲
//! 本體加 DLC，再疊 TruckersMP 的封包。這裡把它組裝成一個替身玩家
//! 檔案（[`profile`]），封包即其 mod，與一般玩家檔案的地圖 mod 同等看待。
//!
//! 封包清單與次序以最近一次 TruckersMP 場次為準，看 game.log
//! （[`mounted`]）並保存下來（[`remember`]）；未有場次之前，先用
//! TruckersMP 啟動器已放進安裝目錄的全部封包（[`packs`]）。只讀
//! TruckersMP 的安裝資料夾與遊戲日誌，其用戶端、資料與快取一概不碰。
//!
//! ProMods 伺服器上 TruckersMP 還會從玩家自己的資料夾掛 ProMods，
//! 與自家封包並列；這類場次（[`promods`]）玩的是 ProMods 地圖，
//! 與一般伺服器的地圖分開保存，不能混為一談。

use std::path::{Path, PathBuf};

use crate::game::Kind;
use crate::places;
use crate::profiles::{self, Profile};

/// TruckersMP 的安裝目錄（`%APPDATA%\TruckersMP\installation`），未安裝則 `None`。
pub fn installation() -> Option<PathBuf> {
    locate_installation(&places::roaming()?)
}

fn locate_installation(roaming: &Path) -> Option<PathBuf> {
    let candidate = roaming.join("TruckersMP").join("installation");
    candidate.join("data").is_dir().then_some(candidate)
}

/// 遊戲種類在 TruckersMP 資料裡的資料夾名。
fn game_folder(kind: Kind) -> &'static str {
    match kind {
        Kind::Ets2 => "ets2",
        Kind::Ats => "ats",
    }
}

/// 某個封包資料夾裡的 `.mp` 檔，按路徑排序。
fn packs_in(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("mp")))
        .collect();
    found.sort();
    found
}

/// TruckersMP 為遊戲 `kind` 備下的封包（自家專屬加兩款遊戲共用）：
/// 共用的排前面，各資料夾內按路徑排序。
pub fn packs(installation: &Path, kind: Kind) -> Vec<PathBuf> {
    let data = installation.join("data");
    ["shared", game_folder(kind)].iter().flat_map(|folder| packs_in(&data.join(*folder).join("mods"))).collect()
}

/// 路徑統一成小寫反斜線寫法，供比對用。
fn normalized(path: &Path) -> String {
    path.to_string_lossy().to_lowercase().replace('/', "\\")
}

/// 封包是否 TruckersMP 自家的（位於其安裝目錄內）。
fn is_own_pack(pack: &Path) -> bool {
    normalized(pack).contains("\\truckersmp\\installation\\")
}

/// 本產品自家的螢幕 mod：插件每場都掛，不算 TruckersMP 的封包。
fn is_own_screens_mod(pack: &Path) -> bool {
    let name = pack.file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default();
    name.starts_with("westplay") && name.ends_with(".scs")
}

/// 日誌一行若是掛進 mod pool 的記錄，取出其裝置路徑。
fn mounted_device(line: &str) -> Option<PathBuf> {
    let device = line.split_once("[fs] device ")?.1.strip_suffix(" mounted to mod pool.")?;
    Some(PathBuf::from(device.replace('/', "\\")))
}

/// 一場 TruckersMP 掛進 mod pool 的封包，按遊戲次序（日誌的掛載次序即
/// Mod Manager 的列表次序，頂部在先），取自 game.log：TruckersMP 自家
/// 的，加上旁邊掛的（ProMods 伺服器上的 ProMods），不含本產品自家的
/// 螢幕 mod。該場不是 TruckersMP 的則回 `None`。
pub fn mounted(log: &str) -> Option<Vec<PathBuf>> {
    let packs: Vec<PathBuf> =
        log.lines().filter_map(mounted_device).filter(|pack| !is_own_screens_mod(pack)).collect();
    packs.iter().any(|pack| is_own_pack(pack)).then_some(packs)
}

/// 一場 TruckersMP 的封包是否來自 ProMods 伺服器：有任何封包掛自
/// TruckersMP 安裝目錄以外即是（它不掛玩家檔案的 mod，例外的只有
/// ProMods 伺服器上的 ProMods）。
pub fn promods(packs: &[PathBuf]) -> bool {
    packs.iter().any(|pack| !is_own_pack(pack))
}

/// 上次保存的 TruckersMP 封包清單（`record` 是本產品自己的檔案），
/// 只留仍存在的；從未保存過則 `None`。
pub fn remembered(record: &Path) -> Option<Vec<PathBuf>> {
    let text = std::fs::read_to_string(record).ok()?;
    let surviving: Vec<PathBuf> =
        serde_json::from_str::<Vec<PathBuf>>(&text).ok()?.into_iter().filter(|pack| pack.is_file()).collect();
    (!surviving.is_empty()).then_some(surviving)
}

/// 保存一場 TruckersMP 掛的封包，供其地圖用到下一場為止；
/// 回傳內容有沒有變。
pub fn remember(record: &Path, packs: &[PathBuf]) -> bool {
    let text = serde_json::to_string_pretty(packs).unwrap_or_default();
    let unchanged = std::fs::read_to_string(record).ok().as_deref() == Some(text.as_str());
    !unchanged && std::fs::write(record, text).is_ok()
}

/// 封包以檔名主幹作套件名。
fn package_name(pack: &Path) -> String {
    pack.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default()
}

/// TruckersMP 在遊戲 `kind` 的地圖，組裝成玩家檔案：原版地圖疊上
/// `packs`。`packs` 是遊戲次序（頂部在先，見 [`mounted`]），玩家檔案
/// 列 mod 是由底至頂，故要倒轉；每包按一般 mod 讀取其地圖內容，
/// `dir` 用作命名來源（TruckersMP 的安裝目錄）。含 ProMods 的
/// （ProMods 地圖）另行命名，與一般地圖分開。
pub fn profile(kind: Kind, dir: &Path, packs: &[PathBuf]) -> Profile {
    let mods = packs
        .iter()
        .rev()
        .map(|pack| {
            let package = package_name(pack);
            profiles::mod_from_files(kind, &package, &package, pack)
        })
        .collect();
    Profile {
        name: if promods(packs) { "TruckersMP ProMods" } else { "TruckersMP" }.into(),
        dir: dir.to_path_buf(),
        cloud: false,
        last_saved: None,
        map: kind.base_map().into(),
        mods,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 一場 TruckersMP 的掛載日誌原貌，中間夾雜其他行。
    const LOG: &str = r"00:00:02.318 : [fs] device C:/Users/someone/Documents/Euro Truck Simulator 2 mounted to user pool.
00:00:02.327 : [zipfs] data1.mp: Created, 198 entries
00:00:02.327 : [fs] device C:\Users\someone\AppData\Roaming\TruckersMP\installation/data/ets2/mods/data1.mp mounted to mod pool.
00:00:02.335 : [fs] device C:\Users\someone\AppData\Roaming\TruckersMP\installation/data/shared/mods/data2.mp mounted to mod pool.
00:00:03.363 : [fs] device C:\Users\someone\AppData\Roaming\TruckersMP\installation/data/ets2/mods/hq_final.mp mounted to mod pool.
00:00:03.513 : [ufs] mod pool: 25 packs, 15514 files, 2540 dirs
00:00:12.784 : [fs] device D:/Games/Euro Truck Simulator 2/dlc_east.scs mounted to scs pool.
00:00:29.354 : [fs] device C:/Users/someone/Documents/WestPlay/westplay.scs mounted to mod pool.
";

    // ProMods 伺服器上：ProMods 封存檔自玩家 mod 資料夾掛入，與 TruckersMP 自家的並列。
    const PROMODS_LOG: &str = r"00:00:02.327 : [fs] device C:\Users\someone\AppData\Roaming\TruckersMP\installation/data/ets2/mods/data1.mp mounted to mod pool.
00:00:02.901 : [fs] device C:/Users/someone/Documents/Euro Truck Simulator 2/mod/promods-eu-map-v284.scs mounted to mod pool.
00:00:02.955 : [fs] device C:/Users/someone/Documents/Euro Truck Simulator 2/mod/promods-eu-models-v284.scs mounted to mod pool.
00:00:29.354 : [fs] device C:/Users/someone/Documents/WestPlay/westplay.scs mounted to mod pool.
";

    #[test]
    fn reads_the_packs_a_truckersmp_session_mounted_in_order() {
        let base = r"C:\Users\someone\AppData\Roaming\TruckersMP\installation\data";
        assert_eq!(
            mounted(LOG),
            Some(vec![
                PathBuf::from(format!(r"{base}\ets2\mods\data1.mp")),
                PathBuf::from(format!(r"{base}\shared\mods\data2.mp")),
                PathBuf::from(format!(r"{base}\ets2\mods\hq_final.mp")),
            ])
        );
    }

    #[test]
    fn a_promods_servers_session_has_promods_beside_truckersmps_packs() {
        let packs = mounted(PROMODS_LOG).unwrap();
        let names: Vec<String> = packs.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["data1.mp", "promods-eu-map-v284.scs", "promods-eu-models-v284.scs"]);
        assert!(promods(&packs));
        assert!(!promods(&mounted(LOG).unwrap()));
        // ProMods 地圖自成一張，封包倒轉成玩家檔案的次序（底部在先）。
        let profile = profile(Kind::Ets2, Path::new(r"C:\nowhere"), &packs);
        assert_eq!(profile.name, "TruckersMP ProMods");
        let order: Vec<&str> = profile.mods.iter().map(|m| m.package.as_str()).collect();
        assert_eq!(order, ["promods-eu-models-v284", "promods-eu-map-v284", "data1"]);
    }

    #[test]
    fn a_session_without_truckersmp_mounted_none() {
        let single_player: String =
            LOG.lines().filter(|line| !line.contains("TruckersMP")).collect::<Vec<_>>().join("\n");
        assert_eq!(mounted(&single_player), None);
    }

    #[test]
    fn finds_the_installation_and_its_packs() {
        let roaming = std::env::temp_dir().join(format!("westplay-tmp-{}", std::process::id()));
        let data = roaming.join("TruckersMP").join("installation").join("data");
        for (folder, file) in [
            ("ets2", "hq_final.mp"),
            ("ets2", "data1.mp"),
            ("shared", "data2.mp"),
            ("ets2", "notes.txt"),
            ("ats", "ats.mp"),
        ] {
            std::fs::create_dir_all(data.join(folder).join("mods")).unwrap();
            std::fs::write(data.join(folder).join("mods").join(file), b"").unwrap();
        }
        let installation = locate_installation(&roaming).unwrap();
        let names: Vec<String> = packs(&installation, Kind::Ets2)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["data2.mp", "data1.mp", "hq_final.mp"]);
        // ATS 的：共用的加其專屬的。
        let ats: Vec<String> = packs(&installation, Kind::Ats)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(ats, ["data2.mp", "ats.mp"]);
        // 按場次掛載次序保存；有封包消失便不再列出。
        let record = roaming.join("truckersmp.json");
        let session =
            vec![data.join("ets2").join("mods").join("hq_final.mp"), data.join("shared").join("mods").join("data2.mp")];
        assert!(remember(&record, &session));
        assert!(!remember(&record, &session));
        assert_eq!(remembered(&record), Some(session.clone()));
        std::fs::remove_file(&session[0]).unwrap();
        assert_eq!(remembered(&record), Some(vec![session[1].clone()]));
        std::fs::remove_dir_all(&roaming).unwrap();
        assert_eq!(locate_installation(&roaming), None);
    }

    #[test]
    fn makes_truckersmp_a_profile_of_the_base_map_with_its_packs_in_order() {
        let mods = r"C:\nowhere\TruckersMP\installation\data\ets2\mods";
        let packs = [PathBuf::from(format!(r"{mods}\data2.mp")), PathBuf::from(format!(r"{mods}\hq_final.mp"))];
        let profile = profile(Kind::Ets2, Path::new(r"C:\nowhere"), &packs);
        assert_eq!(profile.map, "europe");
        assert_eq!(profile.name, "TruckersMP");
        assert_eq!(super::profile(Kind::Ats, Path::new(r"C:\nowhere"), &packs).map, "usa");
        // 遊戲次序（頂部在先）倒轉成玩家檔案次序（底部在先）。
        assert_eq!(profile.mods.iter().map(|m| m.package.as_str()).collect::<Vec<_>>(), ["hq_final", "data2"]);
        // 讀不到的封包會說明原因，且不帶來地圖內容。
        assert!(profile.mods.iter().all(|m| m.problem.is_some()));
    }

    #[test]
    fn empty_and_foreign_logs_have_no_truckersmp_packs() {
        assert_eq!(mounted(""), None);
        // 只有本產品自家的螢幕 mod，不算 TruckersMP 場次。
        assert_eq!(
            mounted("00:00:29.354 : [fs] device C:/Users/someone/Documents/WestPlay/westplay.scs mounted to mod pool.\n"),
            None
        );
        assert!(!promods(&[]));
        // 保存檔不存在或內容損壞，都當從未保存。
        let missing = std::env::temp_dir().join(format!("westplay-tmp-missing-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&missing);
        assert_eq!(remembered(&missing), None);
        std::fs::write(&missing, "not json").unwrap();
        assert_eq!(remembered(&missing), None);
        let _ = std::fs::remove_file(&missing);
    }
}
