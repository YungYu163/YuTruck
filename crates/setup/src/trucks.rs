//! 車機支援的車輛清單，以及玩家的遊戲裡實際有沒有這些車。
//!
//! 車內螢幕由內裝定義裡 `gps_path` 指向的 GPS 腳本繪製；本產品的 mod
//! 只修補其中幾支腳本（`yestplay_shared::screen_layouts` 的版面），所以
//! 「有這台車」與「螢幕畫得出來」是兩回事，下面的判定分開處理。
//!
//! 依遊戲 1.61 的定義：多數車輛用原廠 `/ui/gps.sii`（`generic`，Scania S／R
//! 的 7 吋螢幕亦然）；DAF 2021（XF、XG、XG+）用 `daf_2021_gps.sii`；
//! Scania Smart Dash 內裝（`interior/computers_2025.sui`）用
//! `scania_2025_gps.sii`；Renault T 2024 內裝用 `renault_t_2024_gps.sii`；
//! Iveco S-Way 用 `iveco_sway_ic10_gps.sii`（英國版內裝為
//! `iveco_sway_ic10_gps_mph.sii`）。

use yestplay_mapdata::files::GameFiles;

use crate::game::Kind;
use crate::profiles::Profile;

/// 一台車在遊戲裡的來源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// 遊戲本體或 DLC 自帶，定義在 `def/vehicle/truck/<id>/data.sii`。
    Game(&'static str),
    /// 遊戲自帶的巴士（Coaches DLC 起巴士是獨立車種），定義在
    /// `def/vehicle/bus/<id>/data.sii`。
    Bus(&'static str),
    /// 來自 mod：名稱或檔名須同時含齊這些詞才算找到；已安裝（遊戲
    /// `mod` 資料夾或工作坊）即可，不要求在任何玩家檔案啟用。
    Mod(&'static [&'static str]),
    /// 任何車輛皆可，靠儀表板上的平板，兩款遊戲都有。
    Any,
}

/// 清單上的一台車。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Truck {
    pub id: &'static str,
    /// 玩家認得的英文名稱。
    pub name: &'static str,
    pub source: Source,
    /// 本產品在這台車上使用的螢幕版面（`yestplay_shared::screen_layouts`）；
    /// `None` 表示尚未支援其螢幕。
    pub layout: Option<&'static str>,
}

// 清單條目的簡寫建構子，只供本檔組表用。
const fn stock(id: &'static str, name: &'static str, vehicle: &'static str, layout: &'static str) -> Truck {
    Truck { id, name, source: Source::Game(vehicle), layout: Some(layout) }
}

const fn coach(id: &'static str, name: &'static str, vehicle: &'static str, layout: &'static str) -> Truck {
    Truck { id, name, source: Source::Bus(vehicle), layout: Some(layout) }
}

const fn from_mod(id: &'static str, name: &'static str, words: &'static [&'static str], layout: &'static str) -> Truck {
    Truck { id, name, source: Source::Mod(words), layout: Some(layout) }
}

const fn awaiting_screen(id: &'static str, name: &'static str, vehicle: &'static str) -> Truck {
    Truck { id, name, source: Source::Game(vehicle), layout: None }
}

/// 任何車輛加平板這一項，兩款遊戲共用同一條目。
const TABLET_FOR_ANY: Truck = Truck {
    id: "any-truck-tablet",
    name: "Any truck – with the YestPlay tablet",
    source: Source::Any,
    layout: Some("tablet"),
};

/// ETS2 的清單。
pub const TRUCKS: &[Truck] = &[
    stock("daf-xf-2021", "DAF XF 2021", "daf.2021", "daf-2021"),
    stock("daf-xg-2021", "DAF XG & XG+ 2021", "daf.2021", "daf-2021"),
    stock("daf-xf-electric", "DAF XF Electric", "daf.xf_electric", "daf-2021"),
    stock("daf-xd", "DAF XD", "daf.xd", "daf-2021"),
    from_mod("jasper-daf-2021", "Jasper’s DAF 2021", &["jasper", "daf"], "daf-2021"),
    stock("scania-7", "Scania S and R - 7\" screen", "scania.s_2016", "generic"),
    stock("scania-s-bev", "Scania S BEV - 7\" screen", "scania.s_2024e", "generic"),
    stock("scania-smart-dash", "Scania S and R - Smart Dash", "scania.s_2016", "scania-2025"),
    stock("iveco-sway", "Iveco S-Way", "iveco.sway", "iveco-sway"),
    stock("renault-t-2024", "Renault T (2024)", "renault.t", "renault-t-2024"),
    stock("volvo-fh-2021", "Volvo FH (2021)", "volvo.fh_2021", "volvo-fh"),
    stock("volvo-fh-2024", "Volvo FH (2024)", "volvo.fh_2024", "volvo-fh"),
    // Oyuncuyusbis 的四台巴士 mod，畫面放在其 Gps 部件上（MAN Lion's Coach
    // 用的是儀表板組裡的遊戲原廠可攜導航）。
    from_mod("travego-16-shd", "Mercedes-Benz Travego 16 SHD (Oyuncuyusbis)", &["travego"], "ob-gps"),
    from_mod("man-lions-coach", "MAN Lion's Coach (Oyuncuyusbis)", &["lions", "coach"], "ob-gps"),
    from_mod("setra-s516-hd", "Setra S 516 HD/2 (Oyuncuyusbis)", &["setra", "516"], "ob-gps"),
    from_mod("setra-s531-dt", "Setra S 531 DT (Oyuncuyusbis)", &["setra", "531"], "ob-gps"),
    // Coaches DLC 裡真車配備 CarPlay 的兩台巴士，用其自家螢幕。
    coach("scania-touring", "Scania Touring", "scania.touring_23", "scania-touring"),
    coach("man-lions-coach-2024", "MAN Lion's Coach (2024)", "man.lions_24", "man-lions-24"),
    TABLET_FOR_ANY,
];

/// ATS 的清單：真車有 CarPlay 的型號（螢幕尚未支援前 `layout` 為 `None`），
/// 其餘車輛用平板。
pub const ATS_TRUCKS: &[Truck] = &[
    awaiting_screen("volvo-vnl-2018", "Volvo VNL (2018)", "volvo.vnl2018"),
    awaiting_screen("volvo-vnl-2025", "Volvo VNL (2025)", "volvo.vnl2025"),
    awaiting_screen("volvo-vnr-electric", "Volvo VNR Electric", "volvo.vnr_e"),
    awaiting_screen(
        "freightliner-cascadia-2019",
        "Freightliner Cascadia (2019) - digital dash",
        "freightliner.cascadia2019",
    ),
    awaiting_screen(
        "freightliner-cascadia-2024",
        "Freightliner Cascadia (2024) - digital dash",
        "freightliner.cascadia2024",
    ),
    awaiting_screen("kenworth-t680-2022", "Kenworth T680 (2022)", "kenworth.t680_2022"),
    awaiting_screen("western-star-57x", "Western Star 57X", "westernstar.57x"),
    awaiting_screen("western-star-49x", "Western Star 49X", "westernstar.49x"),
    awaiting_screen("mack-anthem", "Mack Anthem", "mack.anthem"),
    awaiting_screen("mack-pinnacle", "Mack Pinnacle", "mack.pinnacle"),
    awaiting_screen("peterbilt-579", "Peterbilt 579", "peterbilt.579"),
    TABLET_FOR_ANY,
];

/// 依遊戲種類取對應清單。
pub fn trucks(kind: Kind) -> &'static [Truck] {
    match kind {
        Kind::Ets2 => TRUCKS,
        Kind::Ats => ATS_TRUCKS,
    }
}

/// 玩家在某台車上用不用得到車機。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// 車在遊戲裡，螢幕也畫得出來。
    Ready,
    /// 車不在遊戲裡（缺 DLC，或沒裝該 mod）。
    NotInGame,
    /// 車在遊戲裡，但螢幕尚未支援。
    NotYet,
}

/// 遊戲檔案裡有沒有某車種某 id 的定義檔。
fn definition_present(files: &GameFiles, vehicle_dir: &str, id: &str) -> bool {
    files.read(&format!("def/vehicle/{vehicle_dir}/{id}/data.sii")).ok().flatten().is_some()
}

/// mod 車輛在不在：玩家檔案列出的 mod，或已安裝清單（`profiles::installed`），
/// 任一處的名稱／檔名含齊所有關鍵詞即算，不分大小寫、不要求啟用。
fn mod_present(words: &[&str], profiles: &[Profile], installed: &[String]) -> bool {
    let matches_all = |label: &str| {
        let lowered = label.to_lowercase();
        words.iter().all(|word| lowered.contains(word))
    };
    let listed = profiles
        .iter()
        .flat_map(|profile| &profile.mods)
        .any(|entry| matches_all(&format!("{} {}", entry.package, entry.name)));
    listed || installed.iter().any(|label| matches_all(label))
}

/// 單台車的判定：先看車在不在，再看其版面有沒有被 mod 修補到。
fn verdict(truck: &Truck, files: &GameFiles, patched: &[&str], profiles: &[Profile], installed: &[String]) -> Fit {
    let present = match truck.source {
        Source::Game(id) => definition_present(files, "truck", id),
        Source::Bus(id) => definition_present(files, "bus", id),
        Source::Mod(words) => mod_present(words, profiles, installed),
        Source::Any => true,
    };
    if !present {
        return Fit::NotInGame;
    }
    match truck.layout {
        Some(layout) if patched.contains(&layout) => Fit::Ready,
        // 螢幕腳本不在這套遊戲檔案裡，或尚未支援該螢幕。
        _ => Fit::NotYet,
    }
}

/// 逐台判定 `kind` 清單：`files` 是遊戲檔案，`patched` 是 mod 已修補的版面，
/// mod 車輛另看玩家檔案與已安裝清單。
pub fn fit(
    kind: Kind,
    files: &GameFiles,
    patched: &[&str],
    profiles: &[Profile],
    installed: &[String],
) -> Vec<(Truck, Fit)> {
    trucks(kind).iter().map(|truck| (*truck, verdict(truck, files, patched, profiles, installed))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::{MapContent, Mod};
    use yestplay_mapdata::files::Mount;

    fn game_with(trucks: &[&str]) -> (GameFiles, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("yestplay-trucks-{}-{}", std::process::id(), trucks.len()));
        let _ = std::fs::remove_dir_all(&root);
        for id in trucks {
            let dir = root.join("def/vehicle/truck").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("data.sii"), "SiiNunit\n{\n}\n").unwrap();
        }
        (GameFiles::new(vec![Mount::Folder(root.clone())]), root)
    }

    fn profile_with(mods: &[(&str, &str)]) -> Profile {
        let mut profile = Profile::new_player(crate::game::Kind::Ets2);
        profile.mods = mods
            .iter()
            .map(|(package, name)| Mod {
                package: (*package).into(),
                name: (*name).into(),
                files: None,
                categories: vec![],
                author: None,
                map: MapContent::default(),
                problem: None,
            })
            .collect();
        profile
    }

    #[test]
    fn a_bus_is_found_among_the_games_buses() {
        let root = std::env::temp_dir().join(format!("yestplay-trucks-buses-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("def/vehicle/bus/scania.touring_23");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("data.sii"), "SiiNunit\n{\n}\n").unwrap();
        let files = GameFiles::new(vec![Mount::Folder(root.clone())]);
        let fits = fit(Kind::Ets2, &files, &["scania-touring", "man-lions-24"], &[], &[]);
        let _ = std::fs::remove_dir_all(&root);
        let of = |id: &str| fits.iter().find(|(truck, _)| truck.id == id).unwrap().1;
        // Coaches DLC 的 Scania Touring 在巴士定義裡找得到；同 DLC 的 MAN 不在這套遊戲裡。
        assert_eq!(of("scania-touring"), Fit::Ready);
        assert_eq!(of("man-lions-coach-2024"), Fit::NotInGame);
    }

    #[test]
    fn tells_which_trucks_a_player_can_have_yestplay_in() {
        let (files, root) = game_with(&["daf.2021", "scania.s_2016", "iveco.sway"]);
        let profiles = [profile_with(&[("Jaspers_DAF_2021_v1.2", "DAF 2021 Jasper")])];
        let fits = fit(Kind::Ets2, &files, &["generic", "daf-2021"], &profiles, &[]);
        let of = |name: &str| fits.iter().find(|(truck, _)| truck.name.starts_with(name)).unwrap().1;
        assert_eq!(of("DAF XF"), Fit::Ready);
        assert_eq!(of("Jasper"), Fit::Ready);
        assert_eq!(of("Scania S and R - 7"), Fit::Ready);
        // 其螢幕腳本不在這套遊戲檔案裡。
        assert_eq!(of("Scania S and R - Smart Dash"), Fit::NotYet);
        // 版面未被修補（該 DLC 不在這套遊戲檔案裡）。
        assert_eq!(of("Iveco"), Fit::NotYet);
        let with_sway = fit(Kind::Ets2, &files, &["iveco-sway"], &profiles, &[]);
        assert_eq!(with_sway.iter().find(|(truck, _)| truck.name.starts_with("Iveco")).unwrap().1, Fit::Ready);
        // 車不在遊戲裡。
        assert_eq!(of("Renault"), Fit::NotInGame);
        // 平板項：每套遊戲都有，待 mod 帶齊平板版面。
        assert_eq!(of("Any truck"), Fit::NotYet);
        let with_tablet = fit(Kind::Ets2, &files, &["tablet"], &profiles, &[]);
        assert_eq!(with_tablet.iter().find(|(truck, _)| truck.name.starts_with("Any truck")).unwrap().1, Fit::Ready);
        let jasper = |installed: &[String]| {
            fit(Kind::Ets2, &files, &["daf-2021"], &[], installed)
                .iter()
                .find(|(t, _)| t.name.starts_with("Jasper"))
                .unwrap()
                .1
        };
        // 既未安裝、玩家檔案也沒列。
        assert_eq!(jasper(&[]), Fit::NotInGame);
        // 裝在 mod 資料夾（看檔名）、沒在任何玩家檔案啟用，仍算在遊戲裡。
        assert_eq!(jasper(&["Jaspers_DAF_2021_v1.2".into()]), Fit::Ready);
        // 工作坊項目看其 manifest 名稱。
        assert_eq!(jasper(&["DAF 2021 by Jasper".into()]), Fit::Ready);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn atss_trucks_are_its_own_their_screens_not_yet() {
        let (files, root) = game_with(&["volvo.vnl2018", "mack.anthem"]);
        // 原廠螢幕已修補（如 ATS 的 mod）：清單上的車在那邊仍未支援。
        let fits = fit(Kind::Ats, &files, &["generic", "tablet"], &[], &[]);
        let of = |id: &str| fits.iter().find(|(truck, _)| truck.id == id).unwrap().1;
        assert_eq!(of("volvo-vnl-2018"), Fit::NotYet);
        assert_eq!(of("mack-anthem"), Fit::NotYet);
        assert_eq!(of("peterbilt-579"), Fit::NotInGame);
        assert_eq!(of("any-truck-tablet"), Fit::Ready);
        // 不混入 ETS2 的車。
        assert!(fits.iter().all(|(truck, _)| !truck.id.starts_with("daf-")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mod_words_must_all_match_and_case_does_not_matter() {
        let (files, root) = game_with(&[]);
        let jasper = |installed: &[String]| {
            fit(Kind::Ets2, &files, &["daf-2021"], &[], installed)
                .iter()
                .find(|(t, _)| t.id == "jasper-daf-2021")
                .unwrap()
                .1
        };
        // 只中一個關鍵詞不算找到。
        assert_eq!(jasper(&["jasper_something".into()]), Fit::NotInGame);
        assert_eq!(jasper(&["some_daf".into()]), Fit::NotInGame);
        // 全大寫照樣中。
        assert_eq!(jasper(&["JASPER DAF".into()]), Fit::Ready);
        // 清單次序與長度固定，平板項在尾。
        assert_eq!(trucks(Kind::Ets2).len(), 19);
        assert_eq!(trucks(Kind::Ats).len(), 12);
        assert_eq!(trucks(Kind::Ets2).last().unwrap().id, "any-truck-tablet");
        assert_eq!(trucks(Kind::Ats).last().unwrap().id, "any-truck-tablet");
        let _ = std::fs::remove_dir_all(&root);
    }
}
