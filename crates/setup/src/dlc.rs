//! 遊戲自己眼中的 DLC 清單。每個 DLC 封存檔（`dlc_*.scs`）都附一份清單
//! （`<封存檔>.manifest.sii`，內含一個 `dlc_package` 單位），寫明顯示名稱
//! （`display_name: "DLC - Going East!"`）、所屬 Steam 應用（同一 DLC 可拆成
//! 多個封存檔），以及它帶來甚麼（`features[]: map`）。若只數封存檔，塗裝包、
//! 旗幟包這類一物多檔的內容會被誤數成多個 DLC。
//!
//! 地圖擴充的判準是兩項同時成立：清單宣告 `map`，而且封存檔自帶多於一座城市
//! （`def/city/`）。拖車包同樣宣告 `map`（Krone、Feldbinder 各帶來工廠所在
//! 城鎮 Werlte、Winsen），但在 Steam 上歸類為拖車包。以 Steam 頁面為準
//! （2026-10-18）：Going East!、Scandinavia、Vive la France!、Italia、
//! Beyond the Baltic Sea（同時宣告 `cargo`）、Road to the Black Sea、Iberia、
//! West Balkans、Greece 與 Nordic Horizons 是地圖擴充，各帶來 15 至 41 座城市。

use westplay_mapdata::archive::Archive;
use westplay_mapdata::sii;

use crate::game::Game;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dlc {
    /// 封存檔名稱，例如 `dlc_east`。
    pub archive: String,
    /// 遊戲內顯示的名稱，已去掉「DLC - 」前綴，例如 `Going East!`。
    pub name: String,
    /// 所屬 Steam 應用，用來分辨哪些封存檔屬於同一個 DLC。
    pub steam_app: Option<String>,
    /// 是否為地圖擴充（判準見模組說明）。
    pub map: bool,
}

/// 打開某個 DLC 封存檔；打不開時回傳 `None`，該 DLC 仍會以名稱計入。
fn open_archive(game: &Game, archive: &str) -> Option<Archive> {
    Archive::open(&game.dir.join(format!("{archive}.scs"))).ok()
}

/// 讀出封存檔內的清單文字；檔案缺失或讀取失敗時為 `None`。
fn manifest_text(opened: Option<&Archive>, archive: &str) -> Option<String> {
    let bytes = opened?.read(&format!("{archive}.manifest.sii")).ok()??;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// 封存檔自帶的城市數目（`def/city/` 內的檔案數）；列不出來時當作零。
fn carried_cities(opened: Option<&Archive>) -> usize {
    match opened.and_then(|archive| archive.list("def/city").ok().flatten()) {
        Some(listing) => listing.files.len(),
        None => 0,
    }
}

/// 顯示名稱的整理：去掉兩端引號與「DLC - 」前綴，再修剪空白；
/// 整理後若空無一物，退回使用封存檔名稱。
fn tidy_display_name(raw: Option<&str>, archive: &str) -> String {
    let cleaned = raw.map(|name| name.trim_matches('"').trim_start_matches("DLC - ").trim().to_owned());
    match cleaned {
        Some(name) if !name.is_empty() => name,
        _ => archive.to_owned(),
    }
}

/// 清單的 `features` 之中是否宣告了地圖內容。
fn declares_map(package: Option<&sii::Unit>) -> bool {
    match package {
        Some(unit) => unit.all("features").any(|feature| feature == "map"),
        None => false,
    }
}

/// `game` 內的 DLC，依封存檔順序排列。清單讀不到的封存檔仍會計入，名稱用封存檔名。
pub fn read(game: &Game) -> Vec<Dlc> {
    let mut found = Vec::with_capacity(game.dlcs.len());
    for archive in &game.dlcs {
        let opened = open_archive(game, archive);
        let manifest = manifest_text(opened.as_ref(), archive);
        let cities = carried_cities(opened.as_ref());
        found.push(from_manifest(archive, manifest.as_deref(), cities));
    }
    found
}

/// 由封存檔清單與其自帶城市數（`def/city/` 的檔案數）組出一筆 DLC。
pub fn from_manifest(archive: &str, manifest: Option<&str>, cities: usize) -> Dlc {
    let units = match manifest {
        Some(text) => sii::parse(text),
        None => Vec::new(),
    };
    let package = units.iter().find(|unit| unit.class == "dlc_package");
    Dlc {
        archive: archive.to_owned(),
        name: tidy_display_name(package.and_then(|unit| unit.get("display_name")), archive),
        steam_app: package.and_then(|unit| unit.get("steam_app_id")).map(str::to_owned),
        map: cities > 1 && declares_map(package),
    }
}

/// 這批封存檔實際代表多少個 DLC：每個 Steam 應用算一個，
/// 沒有應用的封存檔則各自算一個。
pub fn count(dlcs: &[Dlc]) -> usize {
    let mut identities: Vec<&str> = Vec::with_capacity(dlcs.len());
    for dlc in dlcs {
        identities.push(dlc.steam_app.as_deref().unwrap_or(&dlc.archive));
    }
    identities.sort_unstable();
    identities.dedup();
    identities.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EAST: &str = "SiiNunit\n{\ndlc_package : _nameless.dlc_east {\n\tid: eut2_east\n\tdisplay_name: \"DLC - Going East!\"\n\tsteam_app_id: 227310\n\tfeatures[]: map\n}\n}\n";
    const FLAGS: &str = "SiiNunit\n{\ndlc_package : _nameless.dlc_flags_tr {\n\tdisplay_name: \"DLC - Turkish Paint Jobs\"\n\tsteam_app_id: 388474\n}\n}\n";

    /// 印出本機遊戲的 DLC，以及引導流程如何看待它們（是否地圖擴充）。
    #[test]
    #[ignore = "reads this PC's game"]
    fn lists_the_dlcs_here() {
        let game = crate::places::steam()
            .into_iter()
            .flat_map(|steam| crate::places::steam_libraries(&steam))
            .map(|library| library.join("steamapps").join("common").join("Euro Truck Simulator 2"))
            .find_map(|dir| Game::recognise(&dir))
            .expect("the game");
        for dlc in read(&game) {
            println!(
                "{:28} {:8} map: {:5}  {}",
                dlc.archive,
                dlc.steam_app.as_deref().unwrap_or("-"),
                dlc.map,
                dlc.name
            );
        }
    }

    /// 拖車包與地圖擴充同樣宣告 `map`（帶來工廠所在城鎮），但 Steam 歸類為拖車包：
    /// 一座城市不算地圖擴充；同時宣告 `map` 與 `cargo` 的 Beyond the Baltic Sea 則算。
    #[test]
    fn a_trailer_pack_with_its_factorys_town_is_no_map_expansion() {
        const KRONE: &str = "SiiNunit\n{\ndlc_package : _nameless.dlc_krone {\n\tdisplay_name: \"DLC - Krone Trailer Pack\"\n\tsteam_app_id: 933610\n\tfeatures[]: map\n\tfeatures[]: cargo\n}\n}\n";
        const BALTIC: &str = "SiiNunit\n{\ndlc_package : _nameless.dlc_balt {\n\tdisplay_name: \"DLC - Beyond the Baltic Sea\"\n\tsteam_app_id: 925580\n\tfeatures[]: map\n\tfeatures[]: cargo\n}\n}\n";
        assert!(!from_manifest("dlc_krone", Some(KRONE), 1).map);
        assert!(from_manifest("dlc_balt", Some(BALTIC), 35).map);
    }

    #[test]
    fn reads_a_dlc_from_its_manifest() {
        let east = from_manifest("dlc_east", Some(EAST), 16);
        assert_eq!(east.name, "Going East!");
        assert_eq!(east.steam_app.as_deref(), Some("227310"));
        assert!(east.map);
        let flags = from_manifest("dlc_flags_tr", Some(FLAGS), 0);
        assert_eq!(flags.name, "Turkish Paint Jobs");
        assert!(!flags.map);
        // 沒有清單時，名稱用封存檔名。
        assert_eq!(from_manifest("dlc_odd", None, 0).name, "dlc_odd");
    }

    /// 本機實測：`cargo test -p westplay-setup -- --ignored --nocapture this_pcs_dlcs`
    #[test]
    #[ignore = "looks at the PC's installs"]
    fn reads_this_pcs_dlcs() {
        for game in crate::game::Kind::ALL.into_iter().flat_map(crate::game::find) {
            let dlcs = read(&game);
            let maps: Vec<&str> = dlcs.iter().filter(|dlc| dlc.map).map(|dlc| dlc.name.as_str()).collect();
            println!("{}: {} archives, {} DLCs; maps: {maps:?}", game.dir.display(), dlcs.len(), count(&dlcs));
        }
    }

    #[test]
    fn counts_a_dlcs_archives_once() {
        let metallics = |archive: &str| Dlc {
            archive: archive.into(),
            name: "Metallic Paint Jobs".into(),
            steam_app: Some("1".into()),
            map: false,
        };
        let east = from_manifest("dlc_east", Some(EAST), 16);
        assert_eq!(count(&[metallics("dlc_metallics"), metallics("dlc_metallics2"), east]), 2);
    }

    // 邊界：城市再多，清單沒宣告 map 就不是地圖擴充；宣告了但只有一座城市亦然。
    #[test]
    fn map_needs_both_the_feature_and_more_than_one_city() {
        assert!(!from_manifest("dlc_flags_tr", Some(FLAGS), 40).map);
        assert!(!from_manifest("dlc_east", Some(EAST), 1).map);
        assert!(from_manifest("dlc_east", Some(EAST), 2).map);
        // 沒有清單時既無名稱亦無應用，城市數再多也不算地圖擴充。
        let bare = from_manifest("dlc_bare", None, 99);
        assert_eq!(bare.steam_app, None);
        assert!(!bare.map);
    }

    // 邊界：顯示名稱只剩前綴或空白時退回封存檔名；無應用的封存檔以檔名去重。
    #[test]
    fn empty_display_name_falls_back_and_count_handles_missing_apps() {
        const HOLLOW: &str = "SiiNunit\n{\ndlc_package : _nameless.dlc_hollow {\n\tdisplay_name: \"DLC - \"\n}\n}\n";
        assert_eq!(from_manifest("dlc_hollow", Some(HOLLOW), 0).name, "dlc_hollow");
        assert_eq!(count(&[]), 0);
        let unnamed = |archive: &str| Dlc { archive: archive.into(), name: archive.into(), steam_app: None, map: false };
        assert_eq!(count(&[unnamed("dlc_a"), unnamed("dlc_a"), unnamed("dlc_b")]), 2);
    }
}
