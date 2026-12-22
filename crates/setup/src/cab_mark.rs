//! 駕駛室標記：把一張全透明的小圖放進平板所入貨車的儀表板腳本角落，
//! 讓外掛憑「腳本被繪製」判斷相機身處駕駛室內。
//!
//! 平板是駕駛室模型的一部分，玩家視線移開便不再繪製，單靠平板畫面
//! 無法分辨身在室內與否；但每輛貨車的儀表板腳本只要相機在室內便每幀繪製、
//! 在室外則從不繪製，正好用作標記的載體。
//!
//! 同一腳本路徑可能同時存在於遊戲與多個模組，實際載入哪一份取決於玩家檔案。
//! 因此只標記遊戲自家的腳本、且每個檔案實際載入的都是遊戲那一份時才標記；
//! 其餘情況原樣保留，該貨車改以畫面本身判斷。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use westplay_mapdata::archive::Archive;
use westplay_mapdata::files::{GameFiles, Mount};
use westplay_mapdata::sii;

use crate::tablet::{self, Spot};

/// 標記貼圖的名字，與畫面貼圖放在同一目錄。
pub(crate) const TEXTURE: &str = "cab_mark";
/// 模組內記錄已標記腳本路徑的清單檔（一行一條），供新舊比對。
pub(crate) const LIST: &str = "material/ui/westplay/cab_marks.txt";

/// 一輪標記的結果：已標記的腳本，以及原樣保留的腳本與原因。
#[derive(Debug, Default, PartialEq)]
pub struct Marks {
    /// 每份腳本的路徑與加上標記後的內容。
    pub scripts: Vec<(String, Vec<u8>)>,
    /// 原樣保留的腳本：路徑與原因。
    pub left: Vec<(String, String)>,
}

impl Marks {
    /// 寫進模組的路徑清單內容。
    pub(crate) fn list(&self) -> String {
        self.scripts.iter().map(|(path, _)| format!("{path}\n")).collect()
    }
}

/// 為平板所入的貨車收集標記：貨車來自遊戲本體與已安裝模組，
/// 腳本從遊戲與各模組讀取，並按每個玩家檔案實際載入的副本判斷。
pub fn for_tablet(game: &GameFiles, mods: &[PathBuf], mod_trucks: &[Spot], profiles: &[Vec<PathBuf>]) -> Marks {
    let own_trucks = tablet::trucks(game).unwrap_or_default();
    let truck_names: BTreeSet<&str> =
        own_trucks.iter().chain(mod_trucks).map(|spot| spot.truck.as_str()).collect();
    let mounted_mods: Vec<(PathBuf, GameFiles)> =
        mods.iter().filter_map(|path| Some((path.clone(), mount_single_mod(path)?))).collect();
    collect_marks(game, &mounted_mods, &truck_names, profiles)
}

/// 把單一模組的檔案獨立掛載；打不開便回傳 `None`。
fn mount_single_mod(path: &Path) -> Option<GameFiles> {
    let mount = if path.is_dir() { Mount::Folder(path.to_owned()) } else { Mount::Archive(Archive::open(path).ok()?) };
    Some(GameFiles::new(vec![mount]))
}

/// 每個玩家檔案實際載入的腳本副本（去重）：檔案啟用模組中位置最上、
/// 且持有該腳本者優先，否則用遊戲那一份；兩者皆無的檔案不計。
fn loaded_copies(
    game: &GameFiles,
    by_files: &std::collections::HashMap<&Path, &GameFiles>,
    profiles: &[Vec<PathBuf>],
    path: &str,
) -> Vec<Vec<u8>> {
    let read_from = |files: &GameFiles| files.read(path).ok().flatten();
    let mut copies: Vec<Vec<u8>> = Vec::new();
    for active in profiles {
        let topmost =
            active.iter().rev().filter_map(|files| by_files.get(files.as_path())).find_map(|files| read_from(files));
        if let Some(copy) = topmost.or_else(|| read_from(game))
            && !copies.contains(&copy)
        {
            copies.push(copy);
        }
    }
    copies
}

/// 把標記寫進一份腳本文字；不是 UTF-8 或修補失敗時回傳原因。
fn apply_mark(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let text = String::from_utf8(bytes.to_vec()).map_err(|_| "not UTF-8 text".to_owned())?;
    crate::game_mod::patch_dashboard_script(&text, TEXTURE).map(String::into_bytes)
}

/// 為指定貨車的儀表板腳本收集標記。
///
/// 只標記遊戲自家的腳本，絕不複製模組的腳本或模組改過的副本：
/// 本模組在 TruckersMP 上也會掛載，那裏沒有玩家的模組，
/// 複製進去的模組腳本曾覆蓋其自家腳本令遊戲停止。
/// 模組貨車若指向遊戲腳本則照常標記。
/// 判斷以檔案實際載入的副本為準，未被任何檔案啟用的模組不構成阻礙；
/// 若沒有任何檔案，則要求所有已安裝副本都與遊戲那份相同。
fn collect_marks(
    game: &GameFiles,
    mods: &[(PathBuf, GameFiles)],
    trucks: &BTreeSet<&str>,
    profiles: &[Vec<PathBuf>],
) -> Marks {
    let all_sources = || std::iter::once(game).chain(mods.iter().map(|(_, files)| files));
    let candidate_paths: BTreeSet<String> =
        all_sources().flat_map(|files| dashboard_paths_for(files, trucks)).collect();
    let by_files: std::collections::HashMap<&Path, &GameFiles> =
        mods.iter().map(|(path, files)| (path.as_path(), files)).collect();
    let mut outcome = Marks::default();
    for path in candidate_paths {
        let read_from = |files: &GameFiles| files.read(&path).ok().flatten();
        let loaded = loaded_copies(game, &by_files, profiles, &path);
        // 不是遊戲自家的腳本（只有模組有）：原樣保留，絕不複製進模組。
        let Some(own_copy) = read_from(game) else {
            outcome.left.push((path, "not the game's own (a mod's script)".into()));
            continue;
        };
        if !loaded.iter().all(|copy| *copy == own_copy) {
            outcome.left.push((path, "a profile loads a mod's copy".into()));
            continue;
        }
        if loaded.is_empty() && !all_sources().filter_map(read_from).all(|copy| copy == own_copy) {
            outcome.left.push((path, "a mod brings another copy".into()));
            continue;
        }
        match apply_mark(&own_copy) {
            Ok(marked) => outcome.scripts.push((path, marked)),
            Err(why) => outcome.left.push((path, why)),
        }
    }
    outcome
}

/// 指定貨車在這份檔案中點名的儀表板腳本路徑（遊戲內路徑、無前導斜線），
/// 會跟隨定義檔的 include；加密等非文字定義點名不到任何腳本。
fn dashboard_paths_for(files: &GameFiles, trucks: &BTreeSet<&str>) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for truck in trucks {
        let interior_dir = format!("def/vehicle/truck/{truck}/interior");
        for name in files.list(&interior_dir).unwrap_or_default().iter().filter(|name| name.ends_with(".sii")) {
            for unit in sii::read_units(files, &format!("{interior_dir}/{name}")).unwrap_or_default() {
                if let Some(script) = unit.get("dashboard_path") {
                    paths.insert(script.trim_start_matches('/').to_owned());
                }
            }
        }
    }
    paths
}

/// 已建置模組內的標記是否與 `marks` 完全一致：清單相同，
/// 且每份腳本內容逐字節相同。
pub fn current(marks: &Marks, built: &Path) -> bool {
    let Ok(archive) = Archive::open(built) else { return false };
    let ours = GameFiles::new(vec![Mount::Archive(archive)]);
    let read_from = |path: &str| ours.read(path).ok().flatten();
    read_from(LIST).as_deref() == Some(marks.list().as_bytes())
        && marks.scripts.iter().all(|(path, bytes)| read_from(path).as_ref() == Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 測試用的臨時遊戲檔案資料夾，離開範圍時自動清除。
    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let root = std::env::temp_dir().join(format!("westplay-cab-mark-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for (path, text) in files {
                let path = root.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Self(root)
        }

        fn mount(&self) -> GameFiles {
            GameFiles::new(vec![Mount::Folder(self.0.clone())])
        }

        /// 以已安裝模組的形式交出：檔案路徑連同掛載好的內容。
        fn as_mod(&self) -> (PathBuf, GameFiles) {
            (self.0.clone(), self.mount())
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 遊戲儀表板腳本的典型佈局（節錄）。
    const DASH_TEXT: &str = "SiiNunit\n{\nui::window : _nameless.root {\n window_handler: null\n my_children: 1\n my_children[0]: _nameless._.bckg\n coords_l: 0\n coords_r: 1152\n coords_t: 864\n coords_b: 0\n id: 0\n layer: 0\n my_parent: null\n}\n\nui::text : _nameless._.bckg {\n text: \"<img src=/material/ui/white.mat>\"\n coords_l: 0\n coords_r: 1152\n coords_t: 864\n coords_b: 0\n layer: -1\n my_parent: _nameless.root\n}\n\n}\n";

    /// 內裝定義經 include 點名儀表板，如遊戲本身的做法。
    const INTERIOR_TEXT: &str = "SiiNunit\n{\naccessory_interior_data: day.x.interior\n{\n@include \"dash.sui\"\n}\n}\n";

    #[test]
    fn marks_each_dashboard_the_trucks_interiors_name_through_their_includes() {
        let game = Fixture::new(
            "game",
            &[
                ("def/vehicle/truck/scania.r/interior/day.sii", INTERIOR_TEXT),
                ("def/vehicle/truck/scania.r/interior/dash.sui", "\tdashboard_path: \"/ui/dashboard/scania.sii\"\n"),
                ("ui/dashboard/scania.sii", DASH_TEXT),
                // 另一輛貨車，平板不入，不應標記。
                ("def/vehicle/truck/bus/interior/day.sii", INTERIOR_TEXT),
                ("def/vehicle/truck/bus/interior/dash.sui", "dashboard_path: \"/ui/dashboard/bus.sii\"\n"),
                ("ui/dashboard/bus.sii", DASH_TEXT),
            ],
        );
        let found = collect_marks(&game.mount(), &[], &BTreeSet::from(["scania.r"]), &[]);
        assert_eq!(found.left, []);
        let [(path, text)] = &found.scripts[..] else { panic!("{found:?}") };
        assert_eq!(path, "ui/dashboard/scania.sii");
        let text = String::from_utf8(text.clone()).unwrap();
        assert!(
            text.contains(
                "my_children: 2\n my_children[0]: _nameless._.bckg\n my_children[1]: _nameless.westplay.cab\n"
            )
        );
        assert!(text.contains("<img src=/material/ui/westplay/cab_mark.mat xscale=stretch yscale=stretch>"));
    }

    #[test]
    fn the_mod_built_has_the_mark_and_says_whether_its_marks_are_current() {
        let game = Fixture::new(
            "built",
            &[
                ("def/vehicle/truck/scania.r/interior/day.sii", INTERIOR_TEXT),
                ("def/vehicle/truck/scania.r/interior/dash.sui", "dashboard_path: \"/ui/dashboard/scania.sii\"\n"),
                ("ui/dashboard/scania.sii", DASH_TEXT),
            ],
        );
        let found = collect_marks(&game.mount(), &[], &BTreeSet::from(["scania.r"]), &[]);
        let (bytes, built) = crate::game_mod::build(&game.mount(), &[], &found).unwrap();
        assert_eq!(built.cab_marks, 1);
        let at = game.0.join("westplay.scs");
        std::fs::write(&at, bytes).unwrap();
        let archive = Archive::open(&at).unwrap();
        let read = |path: &str| archive.read(path).unwrap();
        assert_eq!(read(LIST), Some(b"ui/dashboard/scania.sii\n".to_vec()));
        assert_eq!(read("ui/dashboard/scania.sii"), Some(found.scripts[0].1.clone()));
        // 標記貼圖：全透明，尺寸正確。
        let dds = read("material/ui/westplay/cab_mark.dds").unwrap();
        assert_eq!(dds.len(), 148 + westplay_shared::CAB_MARK_WIDTH as usize * 4);
        assert!(dds[148..].iter().all(|&byte| byte == 0));
        drop(archive);
        assert!(current(&found, &at));
        // 腳本改了，或多一份少一份：都不再是現行版本。
        let mut changed = Marks { scripts: found.scripts.clone(), left: Vec::new() };
        changed.scripts[0].1.push(b'\n');
        assert!(!current(&changed, &at));
        assert!(!current(&Marks::default(), &at));
    }

    #[test]
    fn leaves_a_script_whose_installed_copies_differ() {
        let game = Fixture::new("game-differ", &[("ui/dashboard/scania.sii", DASH_TEXT)]);
        let truck = Fixture::new(
            "truck",
            &[
                ("def/vehicle/truck/pgr/interior/day.sii", INTERIOR_TEXT),
                ("def/vehicle/truck/pgr/interior/dash.sui", "dashboard_path: \"/ui/dashboard/scania.sii\"\n"),
            ],
        );
        let trucks = BTreeSet::from(["pgr"]);
        // 模組貨車指向遊戲腳本：照常標記。
        let found = collect_marks(&game.mount(), &[truck.as_mod()], &trucks, &[]);
        assert_eq!(found.scripts.len(), 1);
        // 儀表板模組改了同一腳本：原樣保留。
        let other = DASH_TEXT.replace("white.mat", "black.mat");
        let dashboard_mod = Fixture::new("dashboard", &[("ui/dashboard/scania.sii", &other)]);
        let mods = [truck.as_mod(), dashboard_mod.as_mod()];
        let found = collect_marks(&game.mount(), &mods, &trucks, &[]);
        assert_eq!(found.scripts, []);
        assert_eq!(found.left, [("ui/dashboard/scania.sii".to_owned(), "a mod brings another copy".to_owned())]);
    }

    /// 模組貨車自家的腳本絕不複製進模組，否則在 TruckersMP 上
    /// 會覆蓋其自家同路徑腳本。
    #[test]
    fn never_marks_a_script_only_a_mod_has() {
        let game = Fixture::new("game-none", &[("ui/dashboard/scania.sii", DASH_TEXT)]);
        let car = Fixture::new(
            "car",
            &[
                ("def/vehicle/truck/skoda.superb/interior/day.sii", INTERIOR_TEXT),
                ("def/vehicle/truck/skoda.superb/interior/dash.sui", "dashboard_path: \"/ui/dashboard/skoda.sii\"\n"),
                ("ui/dashboard/skoda.sii", DASH_TEXT),
            ],
        );
        let mods = [car.as_mod()];
        let active = vec![mods[0].0.clone()];
        for profiles in [vec![], vec![active]] {
            let found = collect_marks(&game.mount(), &mods, &BTreeSet::from(["skoda.superb"]), &profiles);
            assert_eq!(found.scripts, []);
            assert_eq!(
                found.left,
                [("ui/dashboard/skoda.sii".to_owned(), "not the game's own (a mod's script)".to_owned())]
            );
        }
    }

    /// 以檔案實際載入的副本為準：未被啟用的儀表板模組不阻礙標記；
    /// 被任一檔案啟用則保留原樣。
    #[test]
    fn marks_the_games_copy_only_where_the_profiles_load_it() {
        let game = Fixture::new("game-profiles", &[("ui/dashboard/scania.sii", DASH_TEXT)]);
        let truck = Fixture::new(
            "truck-profiles",
            &[
                ("def/vehicle/truck/pgr/interior/day.sii", INTERIOR_TEXT),
                ("def/vehicle/truck/pgr/interior/dash.sui", "dashboard_path: \"/ui/dashboard/scania.sii\"\n"),
            ],
        );
        let other = DASH_TEXT.replace("white.mat", "black.mat");
        let dashboard_mod = Fixture::new("dashboard-profiles", &[("ui/dashboard/scania.sii", &other)]);
        let trucks = BTreeSet::from(["pgr"]);
        let mods = [truck.as_mod(), dashboard_mod.as_mod()];
        let (truck_files, dashboard_files) = (mods[0].0.clone(), mods[1].0.clone());
        let marked = |found: &Marks| String::from_utf8(found.scripts[0].1.clone()).unwrap();
        // 已安裝但無檔案啟用：標記遊戲那份。
        let found = collect_marks(&game.mount(), &mods, &trucks, &[vec![truck_files.clone()], vec![]]);
        assert_eq!(found.left, []);
        assert!(marked(&found).contains("white.mat") && marked(&found).contains("westplay.cab"));
        // 在每個檔案或其中一個檔案啟用：載入的是模組副本，保留原樣。
        let both = vec![truck_files.clone(), dashboard_files.clone()];
        for profiles in [vec![both.clone(), vec![dashboard_files.clone()]], vec![both, vec![truck_files]]] {
            let found = collect_marks(&game.mount(), &mods, &trucks, &profiles);
            assert_eq!(found.scripts, []);
            assert_eq!(found.left, [("ui/dashboard/scania.sii".to_owned(), "a profile loads a mod's copy".to_owned())]);
        }
    }

    // --- 邊界補充 ---

    #[test]
    fn empty_marks_have_an_empty_list_and_missing_archive_is_not_current() {
        assert_eq!(Marks::default().list(), "");
        let missing = std::env::temp_dir().join(format!("westplay-cab-mark-missing-{}.scs", std::process::id()));
        assert!(!current(&Marks::default(), &missing));
    }

    #[test]
    fn no_trucks_or_unknown_truck_names_no_dashboards() {
        let game = Fixture::new("game-empty", &[("ui/dashboard/scania.sii", DASH_TEXT)]);
        assert!(dashboard_paths_for(&game.mount(), &BTreeSet::new()).is_empty());
        assert!(dashboard_paths_for(&game.mount(), &BTreeSet::from(["no.such.truck"])).is_empty());
        let found = collect_marks(&game.mount(), &[], &BTreeSet::new(), &[]);
        assert_eq!(found, Marks::default());
    }

    #[test]
    fn unopenable_mod_and_non_utf8_script_are_handled() {
        let missing = std::env::temp_dir().join(format!("westplay-cab-mark-no-mod-{}", std::process::id()));
        assert!(mount_single_mod(&missing).is_none());
        assert_eq!(apply_mark(&[0xff, 0xfe]).unwrap_err(), "not UTF-8 text");
    }
}
